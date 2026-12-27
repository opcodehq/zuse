#!/usr/bin/env python3
"""Package the cloud Desktop (zuse-monitor) for managed bases.

`build` compiles the native programs and the desktop service with Docker (the
`streamer` and `computer` stages of monitor/Dockerfile, Debian bookworm glibc)
and writes one deterministic archive with `archive`. `verify` checks an archive
against its fixed member list and digests. `install` runs on a fresh base
builder as root and places each file at its fixed path; it never extracts a
path from the archive. The X11 packages and the browser are installed by
managed-base-install.sh, not from here.
"""
import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
MONITOR = ROOT / 'monitor'
VERSION = 1
# Where `build` finds what the Dockerfile's stages made.
STAGES = {
    'streamer': {'bin/zuse-capture': '/usr/local/bin/zuse-capture',
                 'bin/zuse-display': '/src/target/release/zuse-display'},
    'computer': {'bin/cu-x11': '/out/cu-x11', 'lib/computer.mjs': '/out/computer.mjs'},
}
# Archive member -> (installed path, mode, source in the checkout or None
# for something `build` makes).
MEMBERS = {
    'bin/zuse-capture': ('/usr/local/bin/zuse-capture', 0o755, None),
    'bin/zuse-display': ('/usr/local/bin/zuse-display', 0o755, None),
    'bin/zuse-monitor': ('/usr/local/bin/zuse-monitor', 0o755, 'guest/zuse-monitor'),
    'bin/zuse-apps': ('/usr/local/bin/zuse-apps', 0o755, 'guest/zuse-apps'),
    'bin/zuse-computer': ('/usr/local/bin/zuse-computer', 0o755, 'guest/zuse-computer'),
    'bin/cu-x11': ('/usr/local/bin/cu-x11', 0o755, None),
    'lib/computer.mjs': ('/usr/local/lib/poof/computer.mjs', 0o644, None),
    'lib/control.py': ('/usr/local/lib/poof/control.py', 0o644, 'demo/control.py'),
    'lib/control.js': ('/usr/local/lib/poof/control.js', 0o644, 'demo/control.js'),
    'lib/desktop_style.py': ('/usr/local/lib/poof/desktop_style.py', 0o644, 'guest/desktop_style.py'),
    'lib/walkthrough_frame.py': ('/usr/local/lib/poof/walkthrough_frame.py', 0o644, 'guest/walkthrough_frame.py'),
    'lib/desktop/Xresources': ('/usr/local/lib/poof/desktop/Xresources', 0o644, 'guest/desktop/Xresources'),
    'lib/desktop/close.xbm': ('/usr/local/lib/poof/desktop/close.xbm', 0o644, 'guest/desktop/close.xbm'),
    'lib/desktop/editor.xml': ('/usr/local/lib/poof/desktop/editor.xml', 0o644, 'guest/desktop/editor.xml'),
    'lib/desktop/gtk.css': ('/usr/local/lib/poof/desktop/gtk.css', 0o644, 'guest/desktop/gtk.css'),
    'lib/desktop/iconify.xbm': ('/usr/local/lib/poof/desktop/iconify.xbm', 0o644, 'guest/desktop/iconify.xbm'),
    'lib/desktop/max.xbm': ('/usr/local/lib/poof/desktop/max.xbm', 0o644, 'guest/desktop/max.xbm'),
    'lib/desktop/max_toggled.xbm': ('/usr/local/lib/poof/desktop/max_toggled.xbm', 0o644, 'guest/desktop/max_toggled.xbm'),
    'lib/desktop/openbox.xml': ('/usr/local/lib/poof/desktop/openbox.xml', 0o644, 'guest/desktop/openbox.xml'),
    'lib/desktop/picom.conf': ('/usr/local/lib/poof/desktop/picom.conf', 0o644, 'guest/desktop/picom.conf'),
    'lib/desktop/themerc': ('/usr/local/lib/poof/desktop/themerc', 0o644, 'guest/desktop/themerc'),
    'share/wallpaper.jpg': ('/usr/local/share/zuse-monitor/wallpaper.jpg', 0o644, 'guest/assets/wallpaper.jpg'),
}
MANIFEST = 'manifest.json'
MAX_MEMBER = 64 * 1024 * 1024
ELF = b'\x7fELF'


def sha(data):
    return hashlib.sha256(data).hexdigest()


def native(name):
    """A compiled program, as opposed to a script or an asset."""
    return MEMBERS[name][2] is None and name.startswith('bin/')


def archive(built, output):
    """Write the archive: fixed members, root-owned, zero mtimes."""
    if output.exists():
        raise ValueError('new_archive_path_required')
    contents = {}
    for name, (_, _, source) in MEMBERS.items():
        data = (MONITOR / source if source else Path(built) / Path(name).name).read_bytes()
        if native(name) and not data.startswith(ELF):
            raise ValueError('native_monitor_program_required')
        contents[name] = data
    manifest = dict(schema=1, monitorVersion=VERSION,
                    files={name: dict(sha256=sha(data), bytes=len(data)) for name, data in contents.items()})
    contents[MANIFEST] = json.dumps(manifest, sort_keys=True, separators=(',', ':')).encode() + b'\n'
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode='w', format=tarfile.PAX_FORMAT) as tar:
        for name in sorted(contents):
            info = tarfile.TarInfo(name)
            info.size = len(contents[name])
            info.mode = MEMBERS[name][1] if name in MEMBERS else 0o644
            info.uid = info.gid = 0
            info.uname = info.gname = 'root'
            info.mtime = 0
            tar.addfile(info, io.BytesIO(contents[name]))
    output.write_bytes(buffer.getvalue())
    return dict(path=str(output), sha256=sha(buffer.getvalue()), bytes=len(buffer.getvalue()))


def read(path):
    """Every member's bytes, after the member list, types and digests check."""
    found = {}
    try:
        with tarfile.open(path, mode='r:') as tar:
            for info in tar:
                if not info.isreg() or info.name in found or info.size > MAX_MEMBER:
                    raise ValueError('monitor_archive_member_invalid')
                if info.name not in MEMBERS and info.name != MANIFEST:
                    raise ValueError('monitor_archive_member_unexpected')
                found[info.name] = tar.extractfile(info).read()
    except tarfile.TarError as error:
        raise ValueError('monitor_archive_invalid') from error
    if set(found) != set(MEMBERS) | {MANIFEST}:
        raise ValueError('monitor_archive_incomplete')
    manifest = json.loads(found.pop(MANIFEST))
    if manifest.get('schema') != 1 or manifest.get('monitorVersion') != VERSION \
            or set(manifest.get('files', {})) != set(MEMBERS):
        raise ValueError('monitor_archive_manifest_invalid')
    for name, data in found.items():
        if manifest['files'][name] != dict(sha256=sha(data), bytes=len(data)):
            raise ValueError('monitor_archive_digest_mismatch')
        if native(name) and not data.startswith(ELF):
            raise ValueError('native_monitor_program_required')
    return found


def verify(path):
    found = read(path)
    return dict(monitorVersion=VERSION, sha256=sha(Path(path).read_bytes()),
                files={name: sha(data) for name, data in sorted(found.items())})


def install(path, root):
    """Place each member at its fixed path under `root`, root-owned."""
    found = read(path)
    for name, (target, mode, _) in MEMBERS.items():
        destination = Path(root) / target.lstrip('/')
        # The installer runs under umask 077; the task user must still read
        # these directories, so new ones get their mode explicitly.
        missing = [p for p in [destination.parent, *destination.parent.parents] if not p.exists()]
        for directory in reversed(missing):
            directory.mkdir(mode=0o755)
            os.chmod(directory, 0o755)
        if destination.is_symlink():
            raise ValueError('monitor_install_target_symlink')
        fd, temporary = tempfile.mkstemp(prefix='.monitor-', dir=destination.parent)
        try:
            with os.fdopen(fd, 'wb') as out:
                out.write(found[name])
                out.flush()
                os.fchmod(out.fileno(), mode)
                if os.geteuid() == 0:
                    os.fchown(out.fileno(), 0, 0)
                os.fsync(out.fileno())
            os.replace(temporary, destination)
        except BaseException:
            Path(temporary).unlink(missing_ok=True)
            raise
    return dict(installed=sorted(target for target, _, _ in MEMBERS.values()))


def build(output, docker):
    """Make every member without a source in Docker, then archive them."""
    if output.exists():
        raise ValueError('new_archive_path_required')
    with tempfile.TemporaryDirectory(prefix='zuse-monitor-bundle-') as work:
        work = Path(work)
        for stage, files in STAGES.items():
            tag = f'zuse-monitor-{stage}:bundle-' + os.urandom(6).hex()
            subprocess.run([docker, 'build', '--target', stage, '--tag', tag,
                            '--file', str(MONITOR / 'Dockerfile'), str(MONITOR)], check=True)
            container = subprocess.run([docker, 'create', tag], check=True, capture_output=True,
                                       text=True).stdout.strip()
            try:
                for name, source in files.items():
                    subprocess.run([docker, 'cp', f'{container}:{source}', str(work / Path(name).name)], check=True)
            finally:
                subprocess.run([docker, 'rm', container], check=False, capture_output=True)
                subprocess.run([docker, 'image', 'rm', tag], check=False, capture_output=True)
        return archive(work, output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='action', required=True)
    command = commands.add_parser('build')
    command.add_argument('--output', required=True, type=Path)
    command.add_argument('--docker', default=shutil.which('docker') or 'docker')
    command = commands.add_parser('archive')
    command.add_argument('--built', required=True, type=Path,
                         help='folder with ' + ', '.join(Path(name).name for files in STAGES.values() for name in files))
    command.add_argument('--output', required=True, type=Path)
    command = commands.add_parser('verify')
    command.add_argument('--archive', required=True, type=Path)
    command = commands.add_parser('install')
    command.add_argument('--archive', required=True, type=Path)
    command.add_argument('--root', default=Path('/'), type=Path)
    args = parser.parse_args()
    try:
        if args.action == 'build':
            result = build(args.output, args.docker)
        elif args.action == 'archive':
            result = archive(args.built, args.output)
        elif args.action == 'verify':
            result = verify(args.archive)
        else:
            result = install(args.archive, args.root)
    except (ValueError, OSError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        print(json.dumps(dict(error=str(error) if isinstance(error, ValueError) else type(error).__name__)),
              file=sys.stderr)
        return 1
    print(json.dumps(result))
    return 0


if __name__ == '__main__':
    sys.exit(main())
