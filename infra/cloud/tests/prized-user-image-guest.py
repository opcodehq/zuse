#!/usr/bin/env python3
"""Prized user image guest helper: tree pins, one detached setup run, sanitize and check."""
import hashlib, importlib.util, json, os, tempfile, unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / 'prized-base' / 'user-image-guest.py'
spec = importlib.util.spec_from_file_location('prized_user_image_guest', SCRIPT)
guest = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guest)

IDLE = {'version': 1, 'bound': False, 'childAlive': False}


class FakeHost:
    def __init__(self):
        self.pids = [4242]
        self.killed = []
        self.launched = []
        self.supervised = 0
        self.ping_reply = dict(IDLE)

    def processes(self):
        return list(self.pids)

    def kill(self, pid):
        self.killed.append(pid)
        self.pids.remove(pid)

    def launch(self, argv):
        self.launched.append(argv)

    def running(self, pid):
        return False

    def supervise(self, layout):
        self.supervised += 1
        (layout.home / '.zuse-data' / '.runtime-supervision').mkdir(exist_ok=True)
        return self.ping_reply

    def ping(self, layout):
        return self.ping_reply

    def sync(self):
        pass


class PrizedUserImageGuestTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='zuse-prized-image-')
        self.addCleanup(temp.cleanup)
        self.layout = guest.Layout(temp.name)
        self.host = FakeHost()
        root = self.layout.root
        for name in ('bin', 'lib/__pycache__', 'libexec/node/bin', 'status', 'recovery', 'boot', 'state',
                     'preparation/secrets', 'preparation/status'):
            (root / name).mkdir(parents=True)
        (root / guest.RUNTIME).write_bytes(b'runtime')
        (root / 'lib/zuse-launch').write_text('#!/bin/sh\n')
        (root / 'libexec/node/bin/node').write_bytes(b'node')
        (root / 'preparation/status/manifest.json').write_text('{}')
        (self.layout.home / 'workspace').mkdir()
        (self.layout.home / '.zuse-data' / '.runtime-supervision').mkdir(parents=True)
        self.runtime = hashlib.sha256(b'runtime').hexdigest()

    def run_main(self, *args):
        from io import StringIO
        import contextlib
        out = StringIO()
        with contextlib.redirect_stdout(out):
            code = guest.main(list(args), self.layout, self.host)
        return code, json.loads(out.getvalue())

    def build(self):
        code, base = self.run_main('baseline', self.runtime)
        self.assertEqual(code, 0, base)
        journal = self.layout.journal
        journal.mkdir(mode=0o700)
        (journal / 'setup.sh').write_text('npm i -g bun\n')
        (journal / 'guest.py').write_text('')
        code, started = self.run_main('setup-start', '600')
        self.assertEqual((code, started['state']), (0, 'running'))
        self.assertEqual(len(self.host.launched), 1)
        (journal / 'exit.json').write_text(json.dumps({'version': 1, 'exitCode': 0}))
        return base['treeSha256']

    def test_setup_waits_for_the_network_and_retries_downloads_without_leaving_wrappers(self):
        from unittest import mock
        self.build()
        journal = self.layout.journal
        (journal / 'exit.json').unlink()
        seen = []

        def run(command, **kwargs):
            seen.append(command)
            path = next(item for item in command if item.startswith('PATH='))
            self.assertTrue(path.startswith('PATH=' + str(journal / 'network') + ':'))
            self.assertTrue((journal / 'network' / 'curl').is_file())
            self.assertIn('RUSTUP_MAX_RETRIES=8', command)
            return mock.Mock(returncode=0)

        with mock.patch.object(guest.subprocess, 'run', run):
            self.assertEqual(guest.setup_run(self.layout, 600, ready=lambda: False), 0)
        self.assertEqual(len(seen), 1)
        self.assertFalse(os.path.lexists(journal / 'network'))
        self.assertTrue((journal / 'setup.log').read_text().startswith('zuse-image: network unreachable'))

    def test_a_changed_runtime_or_managed_file_is_refused(self):
        tree = self.build()
        (self.layout.root / 'lib/zuse-launch').write_text('#!/bin/sh\nexit 1\n')
        code, result = self.run_main('sanitize', self.runtime, tree)
        self.assertEqual((code, result['error']), (3, 'user_image_pinned_file_changed'))
        code, result = self.run_main('baseline', 'f' * 64)
        self.assertEqual((code, result['error']), (3, 'user_image_pinned_file_changed'))

    def test_a_bound_supervisor_or_leaked_credential_fails_the_check(self):
        tree = self.build()
        self.run_main('sanitize', self.runtime, tree)
        self.host.ping_reply = {'version': 1, 'bound': True, 'childAlive': True}
        code, result = self.run_main('check', self.runtime, tree)
        self.assertEqual((code, result['error']), (3, 'user_image_runtime_started'))
        self.host.ping_reply = dict(IDLE)
        (self.layout.home / '.git-credentials').write_text('https://x:y@github.com')
        code, result = self.run_main('check', self.runtime, tree)
        self.assertEqual((code, result['error']), (3, 'user_image_not_clean'))

    def test_sanitize_strips_group_write_from_agent_profiles_and_check_refuses_it(self):
        tree = self.build()
        home = self.layout.home
        (home / '.codex/skills').mkdir(parents=True)
        (home / '.codex/AGENTS.md').write_text('Keep commits small.')
        for path in (home / '.codex', home / '.codex/skills'):
            path.chmod(0o775)
        (home / '.codex/AGENTS.md').chmod(0o664)
        code, result = self.run_main('sanitize', self.runtime, tree)
        self.assertEqual(code, 0, result)
        self.assertEqual((home / '.codex').stat().st_mode & 0o777, 0o755)
        self.assertEqual((home / '.codex/skills').stat().st_mode & 0o777, 0o755)
        self.assertEqual((home / '.codex/AGENTS.md').stat().st_mode & 0o777, 0o644)
        self.assertEqual(self.run_main('check', self.runtime, tree)[0], 0)
        (home / '.codex').chmod(0o775)
        code, result = self.run_main('check', self.runtime, tree)
        self.assertEqual((code, result['error']), (3, 'user_image_agent_profile_unsafe'))
        self.assertEqual(result['detail'], 'Setup script left ~/.codex writable by others. '
                                           'Agents refuse a profile other users can change.')


if __name__ == '__main__':
    unittest.main()
