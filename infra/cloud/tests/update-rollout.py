"""Offline tests for the operator release path. No GH, DB or machine access."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import MagicMock, patch

spec = importlib.util.spec_from_file_location('driver', Path(__file__).parents[1] / 'release.py')
driver = importlib.util.module_from_spec(spec)
spec.loader.exec_module(driver)


class Rollout(unittest.TestCase):
    def run_release(self, kind='codex', *, certification_error=False, missing_reader=False):
        sha = 'a' * 64
        revision = 'b' * 40
        self.operations = []
        env = {'ZUSE_STAGING_RELEASE_DATABASE_URL': 'stage', 'ZUSE_PRODUCTION_RELEASE_DATABASE_URL': 'prod',
               'ZUSE_RELEASE_STAGING_WORKSPACE': 'fixture', 'ZUSE_RELEASE_CERTIFY': '/bin/true'}

        def command(*args, env=None):
            if args[0] == 'zuse-cloud-api':
                self.operations.append((env['ZUSE_CLOUD_RELEASE_DATABASE_URL'], args[1], args[-1]))
            elif args[1] == 'api':
                return revision
            elif args[1:3] == ('run', 'download'):
                tmp = Path(args[-1])
                if kind == 'codex':
                    bundle = dict(sha256=sha, version='0.177.3', architecture='x86_64', agent=kind,
                                  readsStateFormats=[] if missing_reader else [driver.LEGACY])
                    (tmp / 'bundle.json').write_text(json.dumps({'bundle': bundle}))
                else:
                    release = dict(sha256=sha, version='0.28.0+g' + revision[:12])
                    (tmp / 'release.json').write_text(json.dumps({'release': release}))
            return ''

        db = MagicMock()
        db.connect.return_value.__enter__.return_value.execute.return_value.fetchone.side_effect = [
            ('zuse_staging',), ('zuse_production',), (True,), (True,)]
        options = argparse.Namespace(kind=kind, version='0.177.3' if kind == 'codex' else revision,
                                     reader=[], arch='x86_64')
        with patch.dict(os.environ, env), patch.dict('sys.modules', psycopg=db), \
                patch.object(driver, 'run', command), patch.object(driver, 'dispatch', return_value='1') as dispatch, \
                patch.object(subprocess, 'run', side_effect=RuntimeError if certification_error else None):
            driver.release(options)
            if kind == 'codex':
                self.assertIn('reads_state_formats=' + driver.LEGACY, dispatch.call_args.args[1])

    def test_both_release_types_require_staging_first(self):
        for kind, name in [('codex', 'harness-bundle'), ('runtime', 'runtime-release')]:
            self.run_release(kind)
            self.assertEqual(self.operations, [('stage', 'register-' + name, 'staging'),
                                               ('prod', 'register-' + name, 'staging'),
                                               ('prod', 'set-' + name + '-state', 'stable')])

    def test_certification_failure_leaves_production_alone(self):
        with self.assertRaises(RuntimeError):
            self.run_release(certification_error=True)
        self.assertEqual(self.operations, [('stage', 'register-harness-bundle', 'staging')])

    def test_missing_reader_is_never_registered(self):
        with self.assertRaises(SystemExit):
            self.run_release(missing_reader=True)
        self.assertEqual(self.operations, [])


if __name__ == '__main__':
    unittest.main()
