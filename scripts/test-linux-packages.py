#!/usr/bin/env python3
"""Install the DEB or RPM on a disposable computer and update it as a plain user.

Run as root: test-linux-packages.py PROGRAM (deb|rpm). PROGRAM is a built `zuse`
or `zuse-cli`; both contain the updater."""
import contextlib
import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import urllib.request

import distribution
import package

# Licence texts come from a developer's cargo folder and don't matter here.
package.copy_legal = lambda legal: None

INSTALLED = Path('/opt/zuse')
ACCOUNT = 'zuse-check'
PORT = 27960


def step(text):
    print(f'\n== {text}', flush=True)


def wait(what, ready, seconds=60):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if ready():
            return
        time.sleep(0.25)
    raise AssertionError(f'Waited {seconds} seconds for {what}')


def page(address):
    try:
        with urllib.request.urlopen(address, timeout=5) as response:
            return response.read().decode()
    except OSError:
        return None


class Releases:
    """Packages of one program under several versions, and a feed offering one."""

    def __init__(self, program, kind, root):
        self.program, self.kind, self.root = program, kind, root
        self.arch = platform.machine()
        self.base = subprocess.check_output([program, '--version'], text=True).split()[1]
        self.assets = root / 'web'
        self.assets.mkdir()
        (self.assets / 'app.wasm').write_bytes(b'\0asm\1\0\0\0')
        self.feed = root / 'feed'
        self.releases = self.feed / 'releases'
        (self.releases / 'preview').mkdir(parents=True)

    def version(self, number):
        return f'{self.base}-preview.{number}'

    def assemble(self, number):
        name = f'zuse-{self.version(number)}-linux-{self.arch}'
        folder = self.root / name
        if not folder.exists():
            (self.assets / 'index.html').write_text(f'page {number}')
            # Nothing here runs the relay.
            package.assemble(folder, [self.program, self.program, Path('/usr/bin/true')], self.assets, 'linux', self.arch,
                             self.version(number), {'inputs': 'test'})
        return folder

    def installer(self, number):
        folder = self.assemble(number)
        manifest = json.loads((folder / 'manifest.json').read_text())
        getattr(distribution, self.kind)(folder, manifest, self.root)
        return self.root / f'{folder.name}.{self.kind}'

    def offer(self, number):
        folder = self.assemble(number)
        archive = self.releases / f'{folder.name}.tar.gz'
        with tarfile.open(archive, 'w:gz', compresslevel=1) as bundle:
            bundle.add(folder, arcname=folder.name)
        with archive.open('rb') as stream:
            digest = hashlib.file_digest(stream, 'sha256').hexdigest()
        (self.releases / 'preview/manifest.json').write_text(json.dumps(
            {'version': self.version(number), 'files': {archive.name: {'sha256': digest}}}))

    @contextlib.contextmanager
    def served(self):
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=self.feed)
        with http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            yield f'http://127.0.0.1:{server.server_port}'
            server.shutdown()


class Computer:
    def __init__(self, kind, feed):
        self.kind = kind
        subprocess.run(['useradd', '--create-home', ACCOUNT], check=True)
        self.home = Path(f'~{ACCOUNT}').expanduser()
        self.updates = self.home / '.local/share/zuse/system'
        self.environment = {'HOME': str(self.home), 'PATH': '/usr/bin:/bin', 'LANG': 'C.UTF-8',
                            'ZUSE_EDGE_URL': feed, 'ZUSE_IPC_PORT': str(PORT)}

    def install(self, installer):
        tool = 'apt-get' if self.kind == 'deb' else 'dnf'
        subprocess.run([tool, 'install', '-y', str(installer)], check=True, stdout=subprocess.DEVNULL)

    def remove(self):
        tool = 'apt-get' if self.kind == 'deb' else 'dnf'
        subprocess.run([tool, 'remove', '-y', 'zuse'], check=True, stdout=subprocess.DEVNULL)

    def start(self, *command, **options):
        return subprocess.Popen(command, user=ACCOUNT, group=ACCOUNT, extra_groups=[], cwd=self.home,
                                env=self.environment, text=True, **options)

    def run(self, *command):
        process = self.start(*command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        output, _ = process.communicate(timeout=300)
        print(output, end='', flush=True)
        assert process.returncode == 0, f'{command} exited {process.returncode}'
        return output

    def version(self, *command):
        return self.run(*(command or ('zuse',)), '--version').split()[1]

    def copies(self):
        return sorted(path.name for path in self.updates.iterdir() if path.name != 'updates')


def check(releases, computer):
    version = releases.version
    computer.install(releases.installer(1))
    installed = hashlib.sha256((INSTALLED / 'manifest.json').read_bytes()).digest()
    assert computer.version() == version(1)

    step('an update needs no administrator rights')
    releases.offer(2)
    computer.run('zuse', 'update')
    assert computer.version() == version(2)
    assert computer.version('/opt/zuse/libexec/zuse') == version(2)
    assert hashlib.sha256((INSTALLED / 'manifest.json').read_bytes()).digest() == installed
    assert 'up to date' in computer.run('zuse', 'update')

    step('the menu entry, the commands and the service stay with the package')
    assert not (computer.home / '.local/bin').exists()
    assert not (computer.home / '.local/share/applications').exists()
    computer.start('zuse', 'daemon', 'install', stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).wait()
    unit = (computer.home / '.config/systemd/user/zuse.service').read_text()
    assert 'ExecStart=/opt/zuse/libexec/zuse ' in unit, unit
    computer.start('zuse', 'daemon', 'uninstall', stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).wait()

    step('the old server command serves the new page')
    address = f'127.0.0.1:{PORT + 1}'
    server = computer.start('zuse-server', '--listen', address)
    try:
        wait('the page', lambda: page(f'http://{address}/') == 'page 2')
    finally:
        server.kill()
        server.wait()

    step("root doesn't run another account's update")
    root = subprocess.check_output(['zuse', '--version'], env=computer.environment, text=True)
    assert root.split()[1] == version(1), root

    step('a running copy stays until it ends')
    engine = computer.start('zuse', 'headless', stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        # A container's root may not look at another account's process.
        program = str(computer.updates / version(2) / 'libexec/zuse')
        wait('the engine', lambda: program in computer.run('readlink', f'/proc/{engine.pid}/exe'))
        releases.offer(3)
        computer.run('zuse', 'update')
        assert computer.version() == version(3) and computer.copies() == [version(2), version(3)]
        assert engine.poll() is None, 'the engine ended'
    finally:
        engine.kill()
        engine.wait()
    releases.offer(4)
    computer.run('zuse', 'update')
    # Version 3 ran the update to version 4, so it goes with the next one.
    assert computer.version() == version(4) and computer.copies() == [version(3), version(4)]
    assert not list((computer.updates / 'updates').iterdir()), 'a download was left behind'

    step('a newer package takes over')
    computer.install(releases.installer(5))
    assert computer.version() == version(5)

    step('removing the package removes Zuse')
    computer.remove()
    assert not INSTALLED.exists() and not shutil.which('zuse')


def main():
    program, kind = Path(sys.argv[1]).resolve(), sys.argv[2]
    with tempfile.TemporaryDirectory(prefix='zuse-packages-') as temporary:
        root = Path(temporary)
        root.chmod(0o755)
        releases = Releases(program, kind, root)
        with releases.served() as feed:
            check(releases, Computer(kind, feed))
    print(f'The {kind.upper()} passed.')


if __name__ == '__main__':
    main()
