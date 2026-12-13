"""Offline checks for production promotion boundaries; no credentials or uploads."""
import importlib.util
import json
import os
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

    def attempt(self, *, branch='main', target='canary', current=None, digest=None, transition_ok=True):
        sha = 'a' * 64
        self.commands = []
        env = dict(UPDATE_KIND='harness', UPDATE_BUILD_RUN='123', UPDATE_SHA256=sha,
                   UPDATE_STATE=target, ZUSE_CLOUD_RELEASE_DATABASE_URL='operator')
        db = MagicMock()
        db.connect.return_value.__enter__.return_value.execute.return_value.fetchone.side_effect = [
            ('zuse_production',), current, (sha,) if transition_ok else None]

        def command(args, **kwargs):
            self.commands.append(args)
            if args[:3] == ['gh', 'run', 'download']:
                Path(args[-1], 'bundle.json').write_text(json.dumps({'bundle': {'sha256': digest or sha}}))
        run = json.dumps(dict(headBranch=branch, event='workflow_dispatch', conclusion='success',
                              workflowName='Cloud harness bundle')).encode()
        with patch.dict(os.environ, env), patch.dict('sys.modules', psycopg=db), \
                patch.object(promotion.subprocess, 'check_output', return_value=run), \
                patch.object(promotion.subprocess, 'run', side_effect=command):
            promotion.promote()
            self.transitions = [call.args for call in db.connect.return_value.__enter__.return_value.execute.call_args_list if call.args[0].startswith('UPDATE ')]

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
