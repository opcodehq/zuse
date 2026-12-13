"""Transactional launcher/helper backfill on an already running managed guest.

Authenticate the installed base binary through its original gate before seeding
its protected digest entry. Execute the candidate gate's actual argparse/exec
path with the running process's argv; intercept only the final exec to avoid
starting a duplicate runtime. Failed verification never replaces the gate.
"""

import sys
import hashlib
import json
import os
from pathlib import Path
import runpy
import stat
import subprocess
import tempfile
from types import SimpleNamespace

LEGACY = '        if args.runtime_version != manifest["runtimeVersion"]:'
CURRENT = LEGACY[:-1] + ' and not verified_runtime(args):'


def atomic(path, data, mode=0o755):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as out:
        try:
            out.write(data)
            out.flush()
            os.fchmod(out.fileno(), mode)
            os.fsync(out.fileno())
            os.replace(out.name, path)
        finally:
            Path(out.name).unlink(missing_ok=True)
    fd = os.open(path.parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def running_launch():
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            args = (entry / 'cmdline').read_bytes().decode().rstrip('\0').split('\0')
            if '--workspace-id' not in args or 'zuse-cloud-runtime' not in args[0]:
                continue
            env = dict(
                item.split('=', 1)
                for item in (entry / 'environ').read_bytes().decode().split('\0')
                if '=' in item
            )
            return args, env
        except (OSError, UnicodeError, ValueError):
            continue
    raise ValueError('running runtime launch argv unavailable')


VERIFY = r'''
import json,os,runpy,sys
path,root,pin,channel,prefix,raw=sys.argv[1:]
command=json.loads(raw)
os.environ['ZUSE_RUNTIME_BINARY']=command[0]
def checked_exec(binary,argv,environment):
    if argv!=command or binary!=command[0]: raise ValueError('launch argv changed')
    print('verified-runtime-launch-v2')
os.execvpe=checked_exec
sys.argv=[path,'--root',root,'exec','--runtime-version','gate-verification-version','--channel',channel]
if pin:sys.argv+=['--pin',pin]
if prefix=='yes':sys.argv+=['--']
sys.argv+=command
runpy.run_path(path,run_name='__main__')
'''


def install(
    source,
    root=Path('/'),
    owner=0,
    *,
    helper_source=None,
    launch_argv=None,
    harness_root=None,
    pin=None
):
    def check(path, directory=False):
        meta = path.lstat()
        valid = (
            stat.S_ISDIR(meta.st_mode)
            if directory
            else stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1
        )
        if not valid or meta.st_uid != owner or meta.st_mode & 0o022:
            raise ValueError('unsafe runtime gate layout')
        if path != root:
            check(path.parent, True)

    gate = root / 'usr/local/lib/zuse/harness-release.py'
    helper = root / 'usr/local/libexec/zuse/runtime-update.py'
    core = gate.with_name('launch-rust-runtime-core')
    for path in (
        gate,
        helper,
        core,
        root / 'usr/local/share/zuse/runtime-release-signing.pub',
    ):
        check(path)
    if (
        '/usr/local/lib/zuse/harness-release.py' not in core.read_text()
        or 'def store_release(' not in helper.read_text()
    ):
        raise ValueError('unsupported runtime layout')
    environment = {}
    if launch_argv is None:
        launch_argv, environment = running_launch()
    binary = Path(launch_argv[0])
    check(binary)
    if launch_argv[1:2] != ['--workspace-id']:
        raise ValueError('unsupported launch argv')
    harness_root = Path(
        harness_root
        or environment.get('ZUSE_HARNESS_ROOT', root / 'opt/zuse/harnesses')
    )
    pin = Path(pin or environment.get('ZUSE_USER_DATA', root / 'home/zuse/.zuse-data'))
    if pin.is_dir():
        pin = pin / 'cloud-harness-release.json'
    pin = pin if pin.exists() else None
    channel = environment.get('ZUSE_HARNESS_CHANNEL', 'stable')
    old = gate.read_bytes()
    old_helper = helper.read_bytes()
    text = old.decode()
    if source in text and text.count(CURRENT) == 1:
        new = text
    else:
        anchor = 'def environment(args):'
        if (
            text.count(LEGACY) != 1
            or text.count(anchor) != 1
            or 'verified_runtime' in text
        ):
            raise ValueError('unsupported runtime gate')
        new = text.replace(anchor, source + '\n\n' + anchor).replace(LEGACY, CURRENT)
    compile(new, str(gate), 'exec')
    # The base binary is already trusted by the original image gate. This is
    # the only unsigned seed; subsequent entries come from signed root installs.
    version = subprocess.run(
        [str(binary), '--version'],
        capture_output=True,
        text=True,
        timeout=5,
        check=True,
    ).stdout.split()[-1]
    store = root / 'opt/zuse/runtime/releases'
    store.mkdir(parents=True, exist_ok=True)
    check(store, True)
    store.chmod(0o755)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    stored = store / digest / 'zuse-cloud-runtime'
    if not stored.exists():
        original = runpy.run_path(str(gate))
        original['environment'](
            SimpleNamespace(
                root=harness_root,
                pin=pin,
                channel=channel,
                runtime_version=version,
                command=['--'] + launch_argv,
            )
        )
        stored.parent.mkdir(mode=0o755, exist_ok=True)
        check(stored.parent, True)
        stored.parent.chmod(0o755)
        atomic(stored, binary.read_bytes(), 0o555)
    check(stored)
    candidate = None
    helper_candidate = None
    try:
        with tempfile.NamedTemporaryFile(dir=gate.parent, delete=False) as file:
            candidate = Path(file.name)
            file.write(new.encode())
            file.flush()
            os.fchmod(file.fileno(), 0o755)
            os.fsync(file.fileno())
        for prefix in ('yes', 'no'):
            result = subprocess.run(
                [
                    '/usr/bin/python3',
                    '-I',
                    '-B',
                    '-c',
                    VERIFY,
                    str(candidate),
                    str(harness_root),
                    str(pin or ''),
                    channel,
                    prefix,
                    json.dumps(launch_argv),
                ],
                capture_output=True,
                text=True,
                timeout=10,
            )
            if (
                result.returncode
                or result.stdout.strip() != 'verified-runtime-launch-v2'
            ):
                raise ValueError('runtime launch verification failed')
        if helper_source is not None:
            compile(helper_source, str(helper), 'exec')
            with tempfile.NamedTemporaryFile(dir=helper.parent, delete=False) as file:
                helper_candidate = Path(file.name)
                file.write(helper_source.encode())
                file.flush()
                os.fchmod(file.fileno(), 0o555)
                os.fsync(file.fileno())
            result = subprocess.run(
                ['/usr/bin/python3', '-I', '-B', str(helper_candidate), 'capabilities'],
                capture_output=True,
                text=True,
                timeout=5,
                check=True,
            )
            if json.loads(result.stdout).get('prepareVersion') != 1:
                raise ValueError('runtime helper verification failed')
        try:
            if helper_source is not None:
                atomic(helper, helper_source.encode(), 0o555)
            atomic(gate, new.encode())
            receipt = root / 'usr/local/share/zuse/runtime-launch-verified.json'
            atomic(
                receipt,
                json.dumps(
                    {
                        'version': 2,
                        'gateSha256': hashlib.sha256(new.encode()).hexdigest(),
                        'binary': str(binary),
                        'prepareVersion': 1 if helper_source else 0,
                    }
                ).encode(),
                0o644,
            )
        except BaseException:
            atomic(gate, old)
            atomic(helper, old_helper, 0o555)
            raise
    finally:
        if candidate:
            candidate.unlink(missing_ok=True)
        if helper_candidate:
            helper_candidate.unlink(missing_ok=True)
    print('verified-runtime-gate-v2')


def main():
    try:
        install(GATE_SOURCE, helper_source=HELPER_SOURCE)
    except (Exception, SystemExit):
        print('launcher_verification_failed', file=sys.stderr)
        return 3
    return 0


if __name__ == '__main__':
    sys.exit(main())
