"""Offline checks for production promotion boundaries; no credentials or uploads."""
import importlib.util
import json
import os
import subprocess
from pathlib import Path
import unittest
from unittest.mock import MagicMock, patch

spec = importlib.util.spec_from_file_location('promotion', Path(__file__).parents[1] / 'promote.py')
promotion = importlib.util.module_from_spec(spec)
spec.loader.exec_module(promotion)


class Promotion(unittest.TestCase):
    def test_unprotected_production_environment_cannot_promote(self):
        for env in ({},{'protection_rules':[]},{'protection_rules':[{'type':'required_reviewers','reviewers':[]}]}):
            with self.assertRaisesRegex(ValueError,'reviewer approval'):
                promotion.require_approval(env)

    def test_configured_production_reviewers_allow_approval_request(self):
        promotion.require_approval({'protection_rules':[{'type':'required_reviewers','reviewers':[{'type':'User','reviewer':{'id':1}}]}]})

    def attempt(self, *, kind="harness", schema_ready=True, verification_ok=True, branch='main', target='canary', current=None, digest=None, transition_ok=True, baked=True):
        sha = 'a' * 64
        self.commands = []
        env = dict(UPDATE_KIND=kind, UPDATE_BUILD_RUN='123', UPDATE_SHA256=sha,
                   UPDATE_STATE=target, ZUSE_CLOUD_RELEASE_DATABASE_URL='operator')
        db = MagicMock()
        db.connect.return_value.__enter__.return_value.execute.return_value.fetchone.side_effect = [
            ('zuse_production',), *([(schema_ready,)] if kind=='runtime' else []), current,
            *([(baked,)] if kind=='runtime' and target=='stable' else []), (sha,) if transition_ok else None]

        def command(args, **kwargs):
            self.commands.append(args)
            if args[:3] == ['gh', 'run', 'download']:
                field='release' if kind=='runtime' else 'bundle'
                Path(args[-1],field+'.json').write_text(json.dumps({field: {'sha256':digest or sha}}))
            if 'verify' in args and not verification_ok:
                raise subprocess.CalledProcessError(1,args)
        run = json.dumps(dict(headBranch=branch, event='workflow_dispatch', conclusion='success',
                              workflowName='Cloud runtime release' if kind=='runtime' else 'Cloud harness bundle')).encode()
        with patch.dict(os.environ, env), patch.dict('sys.modules', psycopg=db), \
                patch.object(promotion.subprocess, 'check_output', return_value=run), \
                patch.object(promotion.subprocess, 'run', side_effect=command):
            promotion.promote()
            self.transitions = [call.args for call in db.connect.return_value.__enter__.return_value.execute.call_args_list if call.args[0].startswith('UPDATE ')]

    def test_a_runtime_without_a_verified_base_that_boots_it_never_becomes_stable(self):
        # ROLL-10 (2026-12-15, 2026-12-19): a stable runtime no base boots
        # makes every new computer run its first turn on an older runtime.
        with self.assertRaisesRegex(ValueError, 'verified base that boots this runtime'):
            self.attempt(kind='runtime', target='stable', current=('canary',), baked=False)
        self.assertEqual(self.commands, [])
        # With one, the promotion itself re-checks the base, so a base retired
        # after the check cannot let the runtime through.
        self.attempt(kind='runtime', target='stable', current=('canary',))
        query, params = self.transitions[0]
        self.assertIn("state='verified'", query)
        self.assertIn('runtimeSha256', query)
        self.assertEqual(params, ('stable', 'a' * 64, 'canary', 'a' * 64))
        # Canary and CLI bundles are never held by it.
        self.attempt(kind='runtime')
        self.assertNotIn('cloud_managed_bases', self.transitions[0][0])
        self.attempt(target='stable', current=('canary',))
        self.assertNotIn('cloud_managed_bases', self.transitions[0][0])

    def test_review_runtime_canary_and_stable_transitions(self):
        self.attempt(kind='runtime')
        self.assertEqual(self.transitions[0][1],('canary','a'*64,'staging'))
        self.attempt(kind='runtime',target='stable',current=('canary',))
        self.assertEqual(self.transitions[0][1][:3],('stable','a'*64,'canary'))

    def test_review_runtime_schema_preflight_precedes_upload_or_registration(self):
        with self.assertRaisesRegex(ValueError,'migration required'):
            self.attempt(kind='runtime',schema_ready=False)
        self.assertEqual(self.commands,[])

    def test_review_signature_rejection_precedes_production_mutations(self):
        for kind in ('runtime','harness'):
            with self.assertRaises(subprocess.CalledProcessError):
                self.attempt(kind=kind,verification_ok=False)
            self.assertFalse(any('upload' in command or any(str(part).startswith('register-') for part in command) for command in self.commands))

    def test_untrusted_branch_never_downloads(self):
        with self.assertRaises(ValueError):
            self.attempt(branch='feature')
        self.assertEqual(self.commands, [])

    def test_wrong_digest_never_uploads(self):
        with self.assertRaises(ValueError):
            self.attempt(digest='b' * 64)
        self.assertEqual(len(self.commands), 1)

    def test_stable_cannot_skip_canary(self):
        with self.assertRaises(ValueError):
            self.attempt(target='stable', current=('staging',))
        self.assertFalse(any('set-harness-bundle-state' in cmd for cmd in self.commands))

    def test_new_release_registers_staging_then_canary(self):
        self.attempt()
        self.assertEqual(self.commands[-1][1], 'register-harness-bundle')
        self.assertEqual(self.commands[-1][-1], 'staging')
        self.assertEqual(self.transitions[0][1], ('canary', 'a' * 64, 'staging'))

    def test_retirement_during_promotion_is_not_overwritten(self):
        with self.assertRaisesRegex(ValueError, 'state changed'):
            self.attempt(target='stable', current=('canary',), transition_ok=False)
        self.assertEqual(self.commands, [])

    def test_canary_can_promote_to_stable(self):
        self.attempt(target='stable', current=('canary',))
        self.assertEqual(self.transitions[0][1], ('stable', 'a' * 64, 'canary'))
        self.assertEqual(self.commands, [], 'stable must not download an expiring build artifact')
        self.assertFalse(any('register-harness-bundle' in cmd for cmd in self.commands))


if __name__ == '__main__':
    unittest.main()
