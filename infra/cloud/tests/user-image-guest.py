#!/usr/bin/env python3
"""User image guest helper: pins, one detached setup run, sanitize and check."""
import hashlib, importlib.util, json, os, sys, tempfile, time, unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / 'user-image-guest.py'
spec = importlib.util.spec_from_file_location('user_image_guest', SCRIPT)
guest = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guest)


class FakeHost:
    def __init__(self):
        self.units = {guest.UNIT: {'ActiveState': 'inactive', 'SubState': 'dead', 'MainPID': '0', 'Result': 'success'}}
        self.processes = [4242]
        self.killed = []
        self.launched = []
        self.stopped = []
        self.alive = set()

    def unit_state(self, unit):
        return self.units[unit]

    def stop_unit(self, unit):
        self.stopped.append(unit)

    def user_processes(self, uid):
        return list(self.processes)

    def kill(self, pid):
        self.killed.append(pid)
        self.processes.remove(pid)

    def launch(self, argv):
        self.launched.append(argv)

    def running(self, pid):
        return pid in self.alive

    def sync(self):
        pass


class UserImageGuestTest(unittest.TestCase):
    def setUp(self):
        previous = os.umask(0o022)
        self.addCleanup(os.umask, previous)
        self.temp = tempfile.TemporaryDirectory(prefix='zuse-user-image-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.layout = guest.Layout(self.root, uid=os.getuid())
        self.host = FakeHost()
        self.pins = {}
        for name in guest.REQUIRED_PINS:
            path = self.layout.at(guest.PINNED[name][0])
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(name.encode())
            path.chmod(0o644)
            self.pins[name] = hashlib.sha256(name.encode()).hexdigest()
        for name in guest.TASK_DIRECTORIES:
            self.layout.at(name).mkdir(parents=True, exist_ok=True)
        (self.layout.home / '.zuse-data').mkdir(mode=0o700)
        self.layout.journal.mkdir(parents=True)
        (self.layout.journal / 'setup.sh').write_text('echo hi\n')
        (self.layout.journal / 'guest.py').write_text('# runner\n')

    def run_command(self, *argv):
        from io import StringIO
        from contextlib import redirect_stdout
        out = StringIO()
        with redirect_stdout(out):
            code = guest.main(list(argv), self.layout, self.host)
        return code, json.loads(out.getvalue())

    def finish_setup(self, code=0, log='installed pnpm\n'):
        (self.layout.journal / 'setup.log').write_text(log)
        (self.layout.journal / 'exit.json').write_text(json.dumps({'version': 1, 'exitCode': code}))

    def test_an_unreachable_network_is_logged_and_the_wrappers_are_removed(self):
        from unittest import mock
        seen = []

        def run(command, **kwargs):
            seen.append(command[0])
            if command[0] == guest.RUNTIME:
                return mock.Mock(returncode=1)
            self.assertTrue(os.path.lexists(self.layout.at(guest.RETRY_BIN)))
            kwargs['stdout'].write(b'curl: (6) Could not resolve host: sh.rustup.rs\n')
            return mock.Mock(returncode=6)

        with mock.patch.object(guest.subprocess, 'run', run):
            self.assertEqual(guest.setup_run(self.layout, 600, ready=lambda: False), 6)
        log = (self.layout.journal / 'setup.log').read_text()
        self.assertTrue(log.startswith('zuse-image: network unreachable after 60s'), log)
        self.assertFalse(os.path.lexists(self.layout.at(guest.RETRY_BIN)))
        self.assertEqual(json.loads((self.layout.journal / 'exit.json').read_text())['exitCode'], 6)
        self.assertEqual(seen, [guest.RUNTIME, '/usr/bin/timeout'], 'resolver fallback, then the script')

    def test_pins_reject_any_changed_or_writable_pinned_file(self):
        self.assertEqual(self.run_command('pins', json.dumps(self.pins)), (0, {'version': 1, 'pinsVerified': True}))
        runtime = self.layout.at(guest.PINNED['runtimeSha256'][0])
        runtime.write_bytes(b'replaced by the setup script')
        self.assertEqual(self.run_command('pins', json.dumps(self.pins))[1]['error'], 'user_image_pinned_file_changed')
        runtime.write_bytes(b'runtimeSha256')
        runtime.chmod(0o666)
        self.assertEqual(self.run_command('pins', json.dumps(self.pins))[1]['error'], 'user_image_pinned_file_unsafe')
        runtime.chmod(0o644)
        missing = dict(self.pins)
        del missing['helperSha256']
        self.assertEqual(self.run_command('pins', json.dumps(missing))[1]['error'], 'user_image_pins_invalid')

    def test_sanitize_removes_credentials_history_and_journal_but_keeps_tools(self):
        self.finish_setup()
        home = self.layout.home
        for name in ('.bash_history', '.codex/auth.json', '.config/gh/hosts.yml', '.git-credentials',
                     '.ssh/id_ed25519', '.npm/_logs/debug.log', '.docker/config.json', '.aws/credentials'):
            path = home / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text('secret')
        tool = home / '.bun/bin/bun'
        tool.parent.mkdir(parents=True)
        tool.write_text('tool')
        store = home / '.local/share/pnpm/store/v3/index'
        store.parent.mkdir(parents=True)
        store.write_text('warm')
        (home / '.npmrc').write_text('registry=https://registry.npmjs.org/\n//registry.npmjs.org/:_authToken=abc\n')
        (self.layout.at('/home/zuse/workspace') / 'clone').mkdir()
        (self.layout.at('/tmp')).mkdir(exist_ok=True)
        (self.layout.at('/tmp') / 'download.tar').write_text('x')
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['error'], 'user_image_not_clean')
        code, result = self.run_command('sanitize', json.dumps(self.pins))
        self.assertEqual(code, 0, result)
        self.assertTrue(result['sanitized'] and result['credentialsRemoved'] and result['runtimeStopped'])
        self.assertEqual(self.host.killed, [4242])
        self.assertIn(guest.SETUP_UNIT, self.host.stopped)
        for name in ('.bash_history', '.codex/auth.json', '.config/gh', '.git-credentials', '.npm/_logs',
                     '.docker/config.json', '.aws'):
            self.assertFalse(os.path.lexists(home / name), name)
        self.assertEqual(list((home / '.ssh').iterdir()), [])
        self.assertTrue(tool.exists() and store.exists())
        self.assertEqual((home / '.npmrc').read_text(), 'registry=https://registry.npmjs.org/\n')
        self.assertFalse(self.layout.journal.exists())
        self.assertEqual(list(self.layout.at('/home/zuse/workspace').iterdir()), [])
        self.assertEqual(list(self.layout.at('/tmp').iterdir()), [])
        self.assertEqual(self.run_command('check', json.dumps(self.pins)), (0, {'version': 1, 'clean': True, 'pinsVerified': True, 'profilesSafe': True}))

    def test_sanitize_fails_closed(self):
        # Setup still running: nothing is captured.
        self.assertEqual(self.run_command('sanitize', json.dumps(self.pins))[1]['error'], 'user_image_setup_not_finished')
        self.finish_setup()
        # The script started the resident supervisor: the image would carry runtime state.
        self.host.units[guest.UNIT] = {'ActiveState': 'active', 'SubState': 'running', 'MainPID': '99'}
        self.assertEqual(self.run_command('sanitize', json.dumps(self.pins))[1]['error'], 'user_image_runtime_started')
        self.host.units[guest.UNIT] = {'ActiveState': 'inactive', 'SubState': 'dead', 'MainPID': '0'}
        (self.layout.home / '.zuse-data' / 'cloud-runtime-identity.json').write_text('{}')
        self.assertEqual(self.run_command('sanitize', json.dumps(self.pins))[1]['error'], 'user_image_runtime_state_present')
        (self.layout.home / '.zuse-data' / 'cloud-runtime-identity.json').unlink()
        # The script replaced the supervisor: pins catch it before and after.
        supervisor = self.layout.at(guest.PINNED['supervisorSha256'][0])
        supervisor.write_text('patched')
        self.assertEqual(self.run_command('sanitize', json.dumps(self.pins))[1]['error'], 'user_image_pinned_file_changed')

    def test_sanitize_makes_agent_profiles_private_and_check_refuses_unsafe_ones(self):
        self.finish_setup()
        home = self.layout.home
        # What a setup script run under umask 002 leaves behind.
        (home / '.codex/skills/review').mkdir(parents=True)
        (home / '.codex/AGENTS.md').write_text('Keep commits small.')
        (home / '.config/grok').mkdir(parents=True)
        (home / '.claude').mkdir()
        outside = self.root / 'outside'
        outside.mkdir()
        outside.chmod(0o777)
        (home / '.agents').mkdir()
        (home / '.agents/shared').symlink_to(outside)
        for path in (home, home / '.codex', home / '.codex/skills', home / '.codex/skills/review',
                     home / '.config', home / '.config/grok', home / '.claude', home / '.agents'):
            path.chmod(0o775)
        (home / '.codex/AGENTS.md').chmod(0o664)
        code, result = self.run_command('sanitize', json.dumps(self.pins))
        self.assertEqual(code, 0, result)
        for path in (home, home / '.codex', home / '.codex/skills', home / '.codex/skills/review',
                     home / '.config', home / '.config/grok', home / '.claude', home / '.agents'):
            self.assertEqual(path.stat().st_mode & 0o777, 0o755, path)
        self.assertEqual((home / '.codex/AGENTS.md').stat().st_mode & 0o777, 0o644)
        # A link out of home is never followed.
        self.assertEqual(outside.stat().st_mode & 0o777, 0o777)
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['profilesSafe'], True)
        # The verifier refuses a group-writable profile with the new code.
        (home / '.codex').chmod(0o775)
        code, result = self.run_command('check', json.dumps(self.pins))
        self.assertEqual((code, result['error']), (3, 'user_image_agent_profile_unsafe'))
        self.assertEqual(result['detail'], 'Setup script left ~/.codex writable by others. '
                                           'Agents refuse a profile other users can change.')
        (home / '.codex').chmod(0o755)
        # And a profile reached through a link, which sanitize can't fix.
        (home / '.codex').rename(self.root / 'codex-elsewhere')
        (home / '.codex').symlink_to(self.root / 'codex-elsewhere')
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['detail'],
                         'Setup script left ~/.codex as a link. Agents refuse a profile reached through a link.')

    def snapshot(self, branch='main'):
        """A depth-1 bare repository tar, made the way the server makes it."""
        import subprocess, tarfile
        source = self.root / 'source'
        env = {'PATH': '/usr/bin:/bin', 'GIT_CONFIG_GLOBAL': '/dev/null', 'GIT_CONFIG_NOSYSTEM': '1',
               'HOME': str(self.root), 'GIT_AUTHOR_NAME': 'a', 'GIT_AUTHOR_EMAIL': 'a@example.com',
               'GIT_COMMITTER_NAME': 'a', 'GIT_COMMITTER_EMAIL': 'a@example.com'}
        run = lambda *a, cwd=None: subprocess.run(a, cwd=cwd, env=env, check=True, capture_output=True, text=True).stdout.strip()
        run('git', 'init', '-q', '-b', branch, str(source))
        (source / 'README.md').write_text('hello\n')
        run('git', 'add', '.', cwd=source)
        run('git', 'commit', '-q', '-m', 'one', cwd=source)
        (source / 'README.md').write_text('hello again\n')
        run('git', 'commit', '-q', '-am', 'two', cwd=source)
        bare = self.root / 'snapshot.git'
        run('git', 'init', '-q', '--bare', str(bare))
        run('git', '-C', str(bare), '-c', 'fetch.unpackLimit=1', 'fetch', '-q', '--depth=1', '--no-tags',
            'file://' + str(source), f'+refs/heads/{branch}:refs/heads/{branch}')
        commit = run('git', '-C', str(bare), 'rev-parse', f'refs/heads/{branch}')
        out = self.root / 'snapshot.tar'
        with tarfile.open(out, 'w') as archive:
            for name in ('HEAD', 'shallow', 'objects', 'refs'):
                archive.add(bare / name, arcname=name)
        return commit, out.read_bytes()

    def stage(self, key, data):
        sha = hashlib.sha256(data).hexdigest()
        chunks = -(-len(data) // guest.REPO_CHUNK)
        result = self.run_command('repos-stage', key, sha, str(len(data)), str(chunks))[1]
        self.assertEqual(result['chunks'], {})
        for n in range(chunks):
            (self.layout.at(guest.REPO_STAGE) / key / f'chunk.{n}').write_bytes(
                data[n * guest.REPO_CHUNK:(n + 1) * guest.REPO_CHUNK])

    def test_repositories_refuse_remotes_hooks_and_foreign_paths(self):
        import io, tarfile
        commit, data = self.snapshot()
        key = 'd' * 64
        # A snapshot member outside the bare-repository layout is refused.
        buffer = io.BytesIO()
        with tarfile.open(fileobj=io.BytesIO(data)) as source, tarfile.open(fileobj=buffer, mode='w') as archive:
            for member in source.getmembers():
                archive.addfile(member, source.extractfile(member) if member.isfile() else None)
            hook = tarfile.TarInfo('hooks/post-checkout')
            hook.size = 2
            archive.addfile(hook, io.BytesIO(b'#!'))
        self.stage(key, buffer.getvalue())
        self.assertEqual(self.run_command('repos-unpack', key, 'main', commit)[1]['error'], 'user_image_repository_member_invalid')
        self.stage(key, data)
        self.assertEqual(self.run_command('repos-unpack', key, 'main', commit)[0], 0)
        repo = self.layout.at(guest.REPOS) / f'{key}.git'
        guest.remove(self.layout.journal)
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['clean'], True)
        # Something wrote a remote with a token into a baked repository later.
        (repo / 'config').write_text(guest.REPO_CONFIG + '[remote "origin"]\n\turl = https://x:ghp_abc@github.com/a/b.git\n')
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['error'], 'user_image_not_clean')
        (repo / 'config').write_text(guest.REPO_CONFIG)
        (self.layout.at(guest.REPOS) / 'stray').write_text('x')
        self.assertEqual(self.run_command('check', json.dumps(self.pins))[1]['error'], 'user_image_not_clean')


class Clock:
    def __init__(self):
        self.now = 0.0
        self.sleeps = []

    def time(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.now += seconds


class Socket:
    def close(self):
        pass


class NetworkReadyTest(unittest.TestCase):
    def test_waits_for_a_probe_to_connect_with_bounded_backoff(self):
        clock, calls = Clock(), []

        def connect(address, timeout):
            calls.append(address)
            if len(calls) < 7:
                raise OSError(101, 'Network is unreachable')
            return Socket()

        probes = (('a.example', 443), ('b.example', 443))
        self.assertTrue(guest.network_ready(probes, 60, connect, clock.time, clock.sleep))
        self.assertEqual(clock.sleeps, [1, 2, 4])
        self.assertEqual(calls[-1], ('a.example', 443))

    def test_gives_up_at_the_budget(self):
        clock = Clock()

        def connect(address, timeout):
            raise OSError(-3, 'Temporary failure in name resolution')

        self.assertFalse(guest.network_ready((('a.example', 443),), 60, connect, clock.time, clock.sleep))
        self.assertLessEqual(clock.now, 60)
        self.assertEqual(max(clock.sleeps), 8)


class NetworkRetriesTest(unittest.TestCase):
    """The wrappers run for real against stand-in tools on PATH."""

    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix='zuse-image-net-')
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.layout = guest.Layout(self.root / 'vm', uid=os.getuid())
        self.layout.at('/etc/apt/apt.conf.d').mkdir(parents=True)
        self.tools = self.root / 'tools'
        self.tools.mkdir()
        self.count = self.root / 'count'

    def tool(self, name, body):
        path = self.tools / name
        path.write_text('#!/bin/bash\nn=$(( $(cat %s 2>/dev/null || echo 0) + 1 ))\necho $n > %s\n%s'
                        % (self.count, self.count, body))
        path.chmod(0o755)

    def run_wrapper(self, name, *args):
        import subprocess
        guest.install_network_retries(self.layout)
        directory = self.layout.at(guest.RETRY_BIN)
        wrapper = directory / name
        # The installed wrapper drops RETRY_BIN from PATH; point it at this one.
        wrapper.write_text(wrapper.read_text().replace(guest.RETRY_BIN, str(directory)))
        environment = {'PATH': f'{directory}:{self.tools}:/usr/bin:/bin'}
        result = subprocess.run([name, *args], env=environment, capture_output=True, text=True, timeout=60)
        return result, int(self.count.read_text()) if self.count.exists() else 0

    def test_install_and_remove_leave_no_trace_and_check_refuses_leftovers(self):
        guest.install_network_retries(self.layout)
        self.assertEqual(self.layout.at(guest.APT_RETRIES).read_text(), guest.APT_RETRIES_TEXT)
        for name in guest.RETRY_WRAPPERS:
            self.assertEqual((self.layout.at(guest.RETRY_BIN) / name).stat().st_mode & 0o777, 0o755)
        found = guest.leftovers(self.layout)
        self.assertIn(guest.RETRY_BIN, found)
        self.assertIn(guest.APT_RETRIES, found)
        guest.remove_network_retries(self.layout)
        self.assertFalse(os.path.lexists(self.layout.at(guest.RETRY_BIN)))
        self.assertFalse(os.path.lexists(self.layout.at(guest.APT_RETRIES)))

    def test_setup_runs_with_wrappers_first_on_path_and_retry_counts(self):
        command = guest.setup_command(Path('/opt/zuse/user-image'), 600)
        path = next(item for item in command if item.startswith('PATH='))
        self.assertTrue(path.startswith('PATH=' + guest.RETRY_BIN + ':'))
        for setting in guest.RETRY_ENVIRONMENT:
            self.assertIn(setting, command)

    def test_curl_retries_a_failed_lookup_but_not_an_http_error(self):
        self.tool('curl', '[ $n -lt 2 ] && { echo "curl: (6) Could not resolve host" >&2; exit 6; }\necho body\n')
        result, calls = self.run_wrapper('curl', '-fsSL', 'https://example.invalid')
        self.assertEqual((result.returncode, result.stdout, calls), (0, 'body\n', 2), result.stderr)
        self.assertIn('retry 1', result.stderr)
        self.count.unlink()
        self.tool('curl', 'exit 22\n')
        result, calls = self.run_wrapper('curl', '-f', 'https://example.invalid/missing')
        self.assertEqual((result.returncode, calls), (22, 1))

    def test_git_retries_network_fetches_only(self):
        self.tool('git', '[ $n -lt 2 ] && { echo "fatal: unable to access: Could not resolve host: github.com" >&2; exit 128; }\necho cloned\n')
        result, calls = self.run_wrapper('git', 'clone', 'https://github.com/a/b')
        self.assertEqual((result.returncode, result.stdout, calls), (0, 'cloned\n', 2), result.stderr)
        self.count.unlink()
        self.tool('git', 'echo "fatal: repository not found" >&2; exit 128\n')
        result, calls = self.run_wrapper('git', 'clone', 'https://github.com/a/missing')
        self.assertEqual((result.returncode, calls), (128, 1))
        self.count.unlink()
        self.tool('git', 'echo "fatal: Could not resolve host" >&2; exit 1\n')
        result, calls = self.run_wrapper('git', 'status')
        self.assertEqual((result.returncode, calls), (1, 1))

if __name__ == '__main__':
    unittest.main()
