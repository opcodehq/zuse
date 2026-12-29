#!/usr/bin/env python3
"""Exercise `zuse daemon` on a real Windows computer: install, crashes, stop,
updates by Setup, also the one the app starts itself, and removal.

    test-windows-service.py ZUSE_EXE ISCC_EXE

The service belongs to the account that runs this, so use a computer whose
Zuse service may go.
"""
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import winreg

ROOT = Path(__file__).resolve().parents[1]
SERVICE = Path(os.environ['LOCALAPPDATA']) / 'Zuse' / 'service'
PORT = 27954
SUBSYSTEM_OFFSET, WINDOWS_GUI = 0x5c, 2


def step(text):
    print(f'== {text}', flush=True)


def wait(what, check, limit=60):
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.5)
    raise SystemExit(f'Timed out after {limit}s waiting for {what}')


def state():
    try:
        return json.loads((SERVICE / 'state.json').read_text())
    except (FileNotFoundError, PermissionError):
        return {}


def alive(pid):
    listed = subprocess.run(['tasklist', '/FI', f'PID eq {pid}', '/NH', '/FO', 'CSV'],
                            capture_output=True, text=True, check=True).stdout
    return f'"{pid}"' in listed


def kill(pid):
    subprocess.run(['taskkill', '/F', '/PID', str(pid)], check=True)


def tasks():
    listed = subprocess.run(['schtasks', '/Query', '/FO', 'CSV', '/NH'],
                            capture_output=True, text=True, check=True).stdout
    return [line for line in listed.splitlines() if line.startswith('"\\Zuse-')]


def answers(port=PORT):
    with socket.socket() as probe:
        probe.settimeout(1)
        return probe.connect_ex(('127.0.0.1', port)) == 0


def windowed(program):
    """The desktop app's executable is a windowed program and the standalone
    command a console one, which decides how the task starts it."""
    data = bytearray(program.read_bytes())
    header = int.from_bytes(data[0x3c:0x40], 'little') + SUBSYSTEM_OFFSET
    data[header:header + 2] = WINDOWS_GUI.to_bytes(2, 'little')
    program.write_bytes(data)


class Zuse:
    def __init__(self, program, profile):
        self.program, self.profile = program, profile
        self.environment = dict(os.environ, ZUSE_DATA_DIR=str(profile), ZUSE_IPC_PORT=str(PORT))

    def run(self, *arguments, code=0):
        done = subprocess.run([str(self.program), *arguments], env=self.environment, text=True,
                              encoding='utf-8', errors='replace', stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=150)
        print(f'$ zuse {" ".join(arguments)}\n{done.stdout}', flush=True)
        assert (done.returncode == 0) == (code == 0), f'exit code {done.returncode}'
        return done.stdout

    def talk(self):
        """The engine answers on its port, and says so to `zuse status`."""
        wait('the engine to answer', answers)
        engine = wait('its process', lambda: state().get('engine'))
        assert 'Remote access' in self.run('status'), 'the engine did not answer `zuse status`'
        assert f'running (pid {engine})' in self.run('daemon', 'status')
        return engine

    def gone(self):
        """Nothing of the service is left, and the profile is."""
        assert tasks() == [], tasks()
        assert not SERVICE.exists(), list(SERVICE.iterdir())
        assert not list(self.profile.glob('daemon.log*'))
        assert not answers()
        running = subprocess.run(['powershell', '-NoProfile', '-Command',
                                  '(Get-Process | Where-Object Path -eq $env:PROGRAM | Measure-Object).Count'],
                                 env=dict(os.environ, PROGRAM=str(self.program)),
                                 capture_output=True, text=True, check=True).stdout.strip()
        assert running == '0', f'{running} processes left'
        assert (self.profile / 'keep').read_text() == 'conversation data'


def lifecycle(zuse):
    step('install, start and talk to it')
    zuse.run('daemon', 'install')
    engine = zuse.talk()
    supervisor = state()['supervisor']

    step('a second engine on the same profile is refused')
    assert 'already running' in zuse.run('headless', code=1)

    step('kill the engine: it comes back')
    kill(engine)
    wait('a new engine', lambda: state().get('engine') not in (None, engine))
    engine = zuse.talk()
    assert state()['supervisor'] == supervisor and state()['restarts'] == 1, state()

    step('kill the supervisor: its engine ends, and Windows brings both back')
    kill(supervisor)
    wait('the engine without a supervisor to end', lambda: not alive(engine))
    wait('a new supervisor', lambda: state().get('supervisor') != supervisor, 90)
    engine = zuse.talk()

    step('stop, and stay off')
    supervisor = state()['supervisor']
    zuse.run('daemon', 'stop')
    assert not answers() and not alive(engine) and not alive(supervisor)
    assert 'shutting down' in zuse.run('daemon', 'logs'), 'the engine was not stopped gracefully'
    time.sleep(65)  # The task looks every minute.
    assert not answers() and 'not running' in zuse.run('daemon', 'status')
    zuse.run('daemon', 'stop', code=1)

    step('start and restart')
    zuse.run('daemon', 'start')
    engine = zuse.talk()
    zuse.run('daemon', 'restart')
    assert zuse.talk() != engine

    step('a start reads the environment in the Windows settings again')
    zuse.run('daemon', 'stop')
    log = zuse.profile / 'daemon.log'
    size = log.stat().st_size
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, 'Environment', access=winreg.KEY_SET_VALUE) as settings:
        winreg.SetValueEx(settings, 'RUST_LOG', 0, winreg.REG_SZ, 'off')
        try:
            zuse.run('daemon', 'start')
            zuse.talk()
        finally:
            winreg.DeleteValue(settings, 'RUST_LOG')
    assert log.stat().st_size == size, 'the engine still logs'

    step('uninstall leaves nothing behind')
    zuse.run('daemon', 'uninstall')
    zuse.gone()
    assert 'Not installed' in zuse.run('daemon', 'uninstall')


def without_administrator(zuse, root):
    """The same account with its administrator rights taken away."""
    script, log, done = root / 'plain.cmd', root / 'plain.log', root / 'plain.done'
    script.write_text(f'@echo off\nset ZUSE_DATA_DIR={zuse.profile}\nset ZUSE_IPC_PORT={PORT}\n'
                      f'net session >nul 2>&1 && echo ADMINISTRATOR >> "{log}"\n'
                      f'"{zuse.program}" daemon install >> "{log}" 2>&1\n'
                      f'echo %errorlevel% > "{done}"\n')
    subprocess.run(['runas', '/trustlevel:0x20000', f'cmd.exe /d /c "{script}"'], check=True)
    wait('the install', lambda: done.exists() and done.read_text().strip(), 90)
    print(log.read_text(), flush=True)
    assert done.read_text().strip() == '0' and 'ADMINISTRATOR' not in log.read_text()
    zuse.talk()
    zuse.run('daemon', 'uninstall')
    zuse.gone()


def setup(iscc, program, version, root):
    """A Setup of this executable alone; the version makes each one differ."""
    source = root / f'package {version}'
    source.mkdir()
    shutil.copyfile(program, source / 'zuse.exe')
    with (source / 'zuse.exe').open('ab') as stream:
        stream.write(version.encode())
    subprocess.run([str(iscc), '/Qp', f'/DReleaseVersion={version}', f'/DNumericVersion={version}',
                    f'/DSourceDir={source}', f'/DOutputDir={root}', f'/DIconFile={ROOT / "dist/windows/zuse.ico"}',
                    str(ROOT / 'dist/windows/zuse.iss')], check=True)
    return root / f'zuse-{version}-windows-x86_64-setup.exe'


def own_update(iscc, zuse, program, root, engines):
    """What the app does for an update: `apply_setup` in crates/update/src/windows.rs.
    The engine stands in for the app, and a script for the app that opens."""
    reopened, reopen = root / 'reopened', root / 'reopen the app.cmd'
    reopen.write_text(f'@echo %1> "{reopened}"\n')

    def engine(name, port=PORT):
        environment = dict(zuse.environment, ZUSE_DATA_DIR=str(root / name), ZUSE_IPC_PORT=str(port))
        process = subprocess.Popen([str(zuse.program), 'headless'], env=environment, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        engines.append(process)
        wait(f'the {name} engine', lambda: answers(port))
        assert process.poll() is None, f'the {name} engine ended'
        return process

    def update(version, app, relaunch=True):
        reopened.unlink(missing_ok=True)
        return subprocess.Popen([str(setup(iscc, program, version, root)), '/VERYSILENT', '/SUPPRESSMSGBOXES',
                                 '/NORESTART', '/NOCLOSEAPPLICATIONS', f'/WaitFor={app.pid}',
                                 f'/LOG={root / "setup.log"}', *([f'/Relaunch={reopen}'] if relaunch else [])],
                                env=zuse.environment)

    def installed(version):
        return zuse.program.read_bytes().endswith(version.encode())

    step("the app's own update waits for the app, replaces it and opens it again")
    app = engine('app')
    updating = update('0.0.4', app)
    time.sleep(5)
    assert updating.poll() is None and installed('0.0.3') and not reopened.exists()
    app.kill()
    assert updating.wait(120) == 0 and installed('0.0.4')
    wait('the app to open again', lambda: reopened.exists() and reopened.read_text().strip() == 'app')

    step('an update after quitting leaves the app closed')
    app = engine('app')
    updating = update('0.0.5', app, relaunch=False)
    app.kill()
    assert updating.wait(120) == 0 and installed('0.0.5')
    assert not reopened.exists()

    step('an update changes nothing while another Zuse runs, and opens the app again')
    app, other = engine('app'), engine('other', PORT + 1)
    updating = update('0.0.6', app)
    app.kill()
    assert updating.wait(120) != 0 and installed('0.0.5') and other.poll() is None
    wait('the app to open again', reopened.exists)


def updates(iscc, program, profile, root):
    application = root / 'application'
    zuse = Zuse(application / 'zuse.exe', profile)

    def install(version):
        installer = setup(iscc, program, version, root)
        subprocess.run([str(installer), '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART',
                        f'/DIR={application}', f'/LOG={root / "setup.log"}'],
                       check=True, timeout=240, env=zuse.environment)
        assert zuse.program.read_bytes().endswith(version.encode()), 'Setup kept the old program'

    install('0.0.1')
    zuse.run('daemon', 'install')
    engine = zuse.talk()

    step('Setup replaces the running program and starts it again')
    install('0.0.2')
    assert zuse.talk() != engine

    step('Setup leaves a stopped service off')
    zuse.run('daemon', 'stop')
    install('0.0.3')
    assert 'not running' in zuse.run('daemon', 'status')

    engines = []
    try:
        own_update(iscc, zuse, program, root, engines)
    finally:
        for process in engines:
            process.kill()
            process.wait()
    zuse.run('daemon', 'start')
    zuse.talk()

    step("Setup's uninstaller removes the service")
    subprocess.run([str(application / 'unins000.exe'), '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'],
                   check=True, timeout=240, env=zuse.environment)
    wait('the uninstaller', lambda: not zuse.program.exists())
    zuse.gone()


def main():
    built, iscc = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
    with tempfile.TemporaryDirectory(prefix='Zuse service check ', ignore_cleanup_errors=True) as temporary:
        root = Path(temporary).resolve()  # Without 8.3 names.
        # Python makes this folder the administrators' alone.
        subprocess.run(['icacls', str(root), '/grant', f'{os.environ["USERNAME"]}:(OI)(CI)F'], check=True)
        profile = root / 'profile'
        profile.mkdir()
        (profile / 'keep').write_text('conversation data')
        program = root / 'zuse.exe'
        shutil.copyfile(built, program)
        zuse = Zuse(program, profile)
        try:
            print('\n#### The standalone command', flush=True)
            lifecycle(zuse)
            step('install without administrator rights')
            without_administrator(zuse, root)
            print('\n#### A windowed program, like the desktop app', flush=True)
            windowed(program)
            lifecycle(zuse)
            print('\n#### Updates', flush=True)
            updates(iscc, program, profile, root)
        except BaseException:
            print(f'state: {state()}\ntasks: {tasks()}', flush=True)
            for log in [*profile.glob('daemon.log*'), root / 'plain.log', root / 'setup.log']:
                if log.exists():
                    print(f'---- {log.name}\n{log.read_text(errors="replace")[-6000:]}', flush=True)
            subprocess.run([str(built), 'daemon', 'uninstall'])
            raise
    print('The Windows background service passed.')


if __name__ == '__main__':
    main()
