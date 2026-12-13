"""Worker provider-exec payload. No task inputs, no service or process changes.

The worker supplies GATE_SOURCE from the delimited function in harness-release.py.
Patch only the known equality check; preserve the image's own harness implementation.
"""
import os
from pathlib import Path
import stat
import runpy
from types import SimpleNamespace
import tempfile


LEGACY = '        if args.runtime_version != manifest["runtimeVersion"]:'
CURRENT = LEGACY[:-1] + ' and not verified_runtime(args):'


def install(source, root=Path('/'), owner=0):
    def check(path, directory=False):
        meta = path.lstat()
        valid = stat.S_ISDIR(meta.st_mode) if directory else stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1
        if not valid or meta.st_uid != owner or meta.st_mode & 0o022:
            raise ValueError('unsafe runtime gate layout')
        if path != root:
            check(path.parent, True)

    gate = root / 'usr/local/lib/zuse/harness-release.py'
    core = gate.with_name('launch-rust-runtime-core')
    helper = root / 'usr/local/libexec/zuse/runtime-update.py'
    for path in (gate, core, helper, root / 'usr/local/bin/zuse-cloud-runtime',
                 root / 'usr/local/share/zuse/runtime-release-signing.pub'):
        check(path)
    check(root / 'opt/zuse/runtime/releases', True)
    if '/usr/local/lib/zuse/harness-release.py' not in core.read_text() or 'def store_release(' not in helper.read_text():
        raise ValueError('unsupported runtime layout')
    old = gate.read_text()
    if source not in old:
        anchor = 'def environment(args):'
        if (old.count(LEGACY) != 1 or old.count(anchor) != 1 or 'verified_runtime' in old
                or 'args.command' not in old):
            raise ValueError('unsupported runtime gate')
        new = old.replace(anchor, source + '\n\n' + anchor).replace(LEGACY, CURRENT)
        compile(new, str(gate), 'exec')
        with tempfile.NamedTemporaryFile(dir=gate.parent, delete=False) as out:
            try:
                out.write(new.encode())
                out.flush()
                os.fchmod(out.fileno(), 0o755)
                os.fsync(out.fileno())
                os.replace(out.name, gate)
            finally:
                Path(out.name).unlink(missing_ok=True)
    fd = os.open(gate.parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    check(gate)
    installed = gate.read_text()
    if source not in installed or installed.count(CURRENT) != 1:
        raise ValueError('runtime gate not installed')
    # Execute the installed gate, not a substring assertion. The exception must
    # authenticate the installed bytes for both argparse REMAINDER forms and
    # the launcher's binary override. Fail closed; the worker records no receipt.
    namespace = runpy.run_path(str(gate))
    binary = str(root / 'usr/local/bin/zuse-cloud-runtime')
    previous_override = os.environ.get('ZUSE_RUNTIME_BINARY')
    try:
        os.environ['ZUSE_RUNTIME_BINARY'] = binary
        for prefix in ([], ['--']):
            args = SimpleNamespace(command=prefix + [binary, '--workspace-id', 'gate-verification',
                '--api-url', 'https://localhost', '--generation', '1',
                '--storage-incarnation-id', 'gate-verification',
                '--data-dir', '/home/zuse/.zuse-data', '--workspace-root', '/home/zuse/workspace'])
            if not namespace['verified_runtime'](args):
                raise ValueError('installed runtime gate verification failed')
    finally:
        if previous_override is None:
            os.environ.pop('ZUSE_RUNTIME_BINARY', None)
        else:
            os.environ['ZUSE_RUNTIME_BINARY'] = previous_override
    print('verified-runtime-gate-v1')


if __name__ == '__main__':
    install(GATE_SOURCE)
