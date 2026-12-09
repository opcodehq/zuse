"""Private publication Worker deployment: mocked Cloudflare and process boundaries."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
import urllib.error
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / 'publications/deploy.py'
spec = importlib.util.spec_from_file_location('publications_deploy', SCRIPT)
deploy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(deploy)

TOKEN = 'private-cloudflare-token-never-print'
EDGE = 'private-server-edge-token-never-print'
ACCOUNT = 'a' * 32
ZONE = 'b' * 32


class FakeApi:
    def __init__(self, missing=False, managed=False, domains=None):
        self.calls = []
        self.missing = missing
        self.managed = managed
        self.domains = [] if domains is None else domains

    def request(self, method, path, data=None, missing=False):
        self.calls.append((method, path, data))
        if path.startswith('/zones/'):
            return {'name': 'example.com', 'account': {'id': ACCOUNT}}
        if path.endswith('/domains/managed'):
            return {'enabled': self.managed}
        if path.endswith('/domains/custom'):
            return {'domains': self.domains}
        if method == 'GET' and self.missing:
            return None
        return {'name': 'private-publications'}


class Deployment(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.app = self.root / 'app'
        (self.app / 'node_modules/wrangler').mkdir(parents=True)
        (self.app / 'package.json').write_text(json.dumps({'devDependencies': {'wrangler': '4.168.0'}}))
        (self.app / 'node_modules/wrangler/package.json').write_text(json.dumps({'version': '4.168.0'}))
        self.patch = patch.object(deploy, 'APP', self.app)
        self.patch.start()
        self.cf = self.root / 'preview.json'
        self.cf.write_text(json.dumps(dict(token=TOKEN, accountId=ACCOUNT, zoneId=ZONE,
            baseDomain='example.com', accessTeamName='my-team', publicationWorkerService='zuse-publications')))
        self.server = self.root / 'runtime.env'
        self.server.write_text('CLOUD_PUBLICATION_DOMAIN=example.com\n'
            'CLOUD_PUBLICATION_R2_BUCKET=private-publications\n'
            f'CLOUD_PUBLICATION_EDGE_TOKEN={EDGE}\nAPI_ISSUER=https://api.example.com\n')
        self.config = deploy.settings(deploy.parser().parse_args([
            '--deploy', '--cloudflare-config', str(self.cf), '--server-config', str(self.server)]))
        self.commands = []
        self.secret_paths = []

    def tearDown(self):
        self.patch.stop()
        self.temporary.cleanup()

    def runner(self, command, *, env):
        self.commands.append((command, env.copy()))
        if command[-1] == '--version':
            return '1.4.4'
        self.assertNotIn(TOKEN, ' '.join(command))
        self.assertNotIn(EDGE, ' '.join(command))
        if '--secrets-file' in command:
            path = Path(command[command.index('--secrets-file') + 1])
            self.secret_paths.append(path)
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            self.assertEqual(json.loads(path.read_text()), {'CONTROL_TOKEN': EDGE})
            self.assertEqual(env['CLOUDFLARE_API_TOKEN'], TOKEN)
        else:
            self.assertNotIn('CLOUDFLARE_API_TOKEN', env)
        return ''

    def test_default_dry_run_builds_without_remote_calls_or_persisting_secrets(self):
        api = FakeApi()
        with patch.dict(os.environ, {'CLOUDFLARE_API_TOKEN': 'ambient-token'}):
            report = deploy.package(self.config, self.root / 'bundle', 'bun', runner=self.runner, api=api)
        self.assertEqual(api.calls, [])
        self.assertEqual(report['status'], 'dry-run')
        self.assertFalse(report['remoteChanges'])
        self.assertIn('--dry-run', self.commands[-1][0])
        generated = json.loads(Path(report['config']).read_text())
        self.assertFalse(generated['workers_dev'])
        self.assertFalse(generated['preview_urls'])
        self.assertNotIn('routes', generated)
        self.assertNotIn('route', generated)
        self.assertEqual(generated['r2_buckets'], [{'binding': 'PUBLICATIONS', 'bucket_name': 'private-publications'}])
        for path in (self.root / 'bundle').rglob('*'):
            if path.is_file():
                self.assertNotIn(TOKEN, path.read_text())
                self.assertNotIn(EDGE, path.read_text())
        self.assertNotIn(TOKEN, json.dumps(report))
        self.assertNotIn(EDGE, json.dumps(report))

    def test_deploy_creates_only_a_missing_private_bucket_and_passes_secret_by_private_file(self):
        api = FakeApi(missing=True)
        report = deploy.package(self.config, self.root / 'bundle', 'bun', deploy=True,
                                runner=self.runner, api=api)
        mutations = [(method, body) for method, _path, body in api.calls if method != 'GET']
        self.assertEqual(mutations, [('POST', {'name': 'private-publications'})])
        self.assertEqual(report['status'], 'deployed')
        self.assertEqual(len(self.secret_paths), 1)
        self.assertFalse(self.secret_paths[0].exists())
        self.assertIn('--dry-run', self.commands[-2][0])
        self.assertNotIn('--dry-run', self.commands[-1][0])

    def test_public_or_unverified_bucket_fails_before_worker_upload_without_changing_access(self):
        for managed, domains in [(True, []), (False, [{'enabled': True}]),
                                 (None, []), (False, [{'domain': 'public.example.com'}])]:
            with self.subTest(managed=managed, domains=domains):
                self.commands.clear()
                api = FakeApi(managed=managed, domains=domains)
                with self.assertRaisesRegex(deploy.DeployError, 'public access'):
                    deploy.package(self.config, self.root / 'bundle', 'bun', deploy=True,
                                   runner=self.runner, api=api)
                self.assertTrue(all(method == 'GET' for method, _path, _data in api.calls))
                self.assertFalse(any('--secrets-file' in command for command, _env in self.commands))

    def test_control_token_must_match_the_exact_server_secret(self):
        token_file = self.root / 'token'
        token_file.write_text('different-edge-token\n')
        args = deploy.parser().parse_args(['--deploy', '--cloudflare-config', str(self.cf),
            '--server-config', str(self.server), '--control-token-file', str(token_file)])
        with self.assertRaisesRegex(deploy.DeployError, 'must equal'):
            deploy.settings(args)
        token_file.write_text(EDGE + '\n')
        self.assertEqual(deploy.settings(args)['edge_token'], EDGE)

    def test_cloudflare_http_failure_discards_response_bodies_and_credentials(self):
        api = deploy.Cloudflare(TOKEN)
        error = urllib.error.HTTPError('https://api.cloudflare.com/client/v4/test', 403,
                                      TOKEN, {}, io.BytesIO(EDGE.encode()))
        with patch.object(api.opener, 'open', side_effect=error):
            with self.assertRaises(deploy.DeployError) as caught:
                api.request('GET', '/test')
        self.assertIn('403', str(caught.exception))
        self.assertNotIn(TOKEN, str(caught.exception))
        self.assertNotIn(EDGE, str(caught.exception))

    def test_unexpected_tool_errors_never_print_credentials(self):
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(deploy, 'package', side_effect=RuntimeError(TOKEN + EDGE)), \
                contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = deploy.main(['--outdir', str(self.root / 'output')])
        self.assertEqual(code, 1)
        self.assertNotIn(TOKEN, stdout.getvalue() + stderr.getvalue())
        self.assertNotIn(EDGE, stdout.getvalue() + stderr.getvalue())


if __name__ == '__main__':
    unittest.main()
