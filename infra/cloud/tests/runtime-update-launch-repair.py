#!/usr/bin/env python3
"""Cold launch after an in-place update the image's harness gate refuses.

End to end with the real launcher (launch-runtime.sh), harness gate
(harness-release.py), root swap helper (runtime-update.py) and the server's
repair step (runtime-update-launch-repair.py), against temp roots owned by the
current user. No credentials, accounts or network.
"""
import hashlib
import base64
import json
import os
from pathlib import Path
import platform
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
REPAIR = ROOT / 'runtime-update-launch-repair.py'


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':')).encode()


def runtime(version):
    return ('#!/bin/sh\n' +
            f'if [ "$1" = --version ]; then echo "zuse-cloud-runtime {version}"; exit 0; fi\n' +
            'if [ "$1" = runtime-capabilities ]; then printf \'{"version":1,"runtimeSha256":"%s"}\\n\' "$(sha256sum "$0" | cut -d" " -f1)"; exit 0; fi\n' +
            '[ "${ZUSE_TEST_FAIL_LAUNCH:-0}" != 1 ] || exit 1\n' +
            f'echo "{version} $*" > "$ZUSE_TEST_LAUNCHED"\n').encode()


def sha(data):
    return hashlib.sha256(data).hexdigest()


@unittest.skipUnless(sys.platform == 'linux', 'Linux launcher and helper')
class LaunchRepairTest(unittest.TestCase):
    def setUp(self):
        os.umask(0o022)
        self.temp = tempfile.TemporaryDirectory(prefix='zuse-launch-repair-')
        self.addCleanup(self.temp.cleanup)
        root = self.root = Path(self.temp.name)
        uid, gid = str(os.getuid()), str(os.getgid())
        # The image's harness release, built for runtime 1.0.0.
        self.harness = root / 'opt/zuse/harnesses'
        agent = b'#!/bin/sh\nexit 0\n'
        manifest = dict(schema=2, platform='linux-' + platform.machine(), runtimeVersion='1.0.0',
                        adapterRevision='a' * 40, stateFormat='synthetic',
                        harnesses={a: dict(version='1.2.3', sha256=sha(agent)) for a in ('claude', 'codex', 'grok')})
        identifier = sha(canonical(manifest))
        release = self.harness / 'releases' / identifier
        release.mkdir(parents=True)
        for name in manifest['harnesses']:
            (release / name).write_bytes(agent)
            (release / name).chmod(0o555)
        (release / 'manifest.json').write_bytes(canonical(manifest))
        (self.harness / '.release-lock').touch()
        # Task data: identity, harness pin, a staged newer release.
        self.data = root / 'home/zuse/.zuse-data'
        self.updates = self.data / 'runtime-updates'
        (self.updates / 'staged').mkdir(parents=True, mode=0o700)
        for path in (self.data.parent, self.data, self.updates):
            path.chmod(0o700)
        (self.data / 'cloud-runtime-identity.json').write_text('{}')
        (self.data / 'cloud-harness-release.json').write_text(json.dumps({'release': identifier}))
        self.workspace = root / 'home/zuse/workspace'
        self.workspace.mkdir()
        # Root side: the base runtime (1.0.0) kept as `previous`, the in-place
        # update (1.1.0) installed and committed.
        self.state = root / 'var/lib/zuse/runtime-update'
        self.state.mkdir(parents=True)
        self.runtime_root = root / 'opt/zuse/runtime'
        self.runtime_root.mkdir(parents=True)
        (root / 'bin').mkdir()
        self.installed = root / 'bin/zuse-cloud-runtime'
        self.old, self.new = runtime('1.0.0'), runtime('1.1.0')
        (self.runtime_root / 'previous').write_bytes(self.old)
        (self.runtime_root / 'previous').chmod(0o555)
        self.install(self.new)
        self.journal = dict(version=1, updateId='update-1', sha256=sha(self.new),
                            previousSha256=sha(self.old), phase='committed', updatedAt=1)
        (self.state / 'journal.json').write_bytes(canonical(self.journal))
        staged = self.updates / 'staged' / ('d' * 64)
        staged.mkdir(mode=0o700)
        (staged / 'zuse-cloud-runtime').write_bytes(runtime('1.2.0'))
        (staged / 'release.json').write_text('{}')
        self.repair_script=root/'repair.py'
        self.repair_script.write_text(REPAIR.read_text().replace('stat.st_uid != 0',f'stat.st_uid != {os.getuid()}'))
        self.launched = root / 'launched'
        self.status = root / 'var/lib/zuse/workspace'
        self.status.mkdir(parents=True)
        self.env = {
            'PATH': os.environ['PATH'],
            # The launcher's own environment (launch-rust-runtime + retained launch).
            'ZUSE_HARNESS_ROOT': str(self.harness), 'ZUSE_HARNESS_CHANNEL': 'staging',
            'ZUSE_HARNESS_RELEASE_TOOL': str(ROOT / 'harness-release.py'),
            'ZUSE_RUNTIME_RETAINED': 'true', 'ZUSE_CLOUD_WORKSPACE_ID': 'workspace-fixture',
            'ZUSE_API_URL': 'https://api.example.test', 'ZUSE_RUNTIME_GENERATION': '1',
            'ZUSE_STORAGE_INCARNATION_ID': 'disk-fixture', 'ZUSE_USER_DATA': str(self.data),
            'ZUSE_CLOUD_WORKSPACE_ROOT': str(self.workspace), 'ZUSE_RUNTIME_BINARY': str(self.installed),
            'ZUSE_WORKSPACE_RUNTIME_STATUS_DIR': str(self.status), 'ZUSE_TEST_LAUNCHED': str(self.launched),
            # Repair step and root helper paths.
            'ZUSE_LAUNCH_REPAIR_STATE_DIR': str(self.state), 'ZUSE_LAUNCH_REPAIR_INSTALLED': str(self.installed),
            'ZUSE_LAUNCH_REPAIR_PREVIOUS': str(self.runtime_root / 'previous'),
            'ZUSE_LAUNCH_REPAIR_DATA_DIR': str(self.data), 'ZUSE_LAUNCH_REPAIR_HARNESS_ROOT': str(self.harness),
            'ZUSE_LAUNCH_REPAIR_HELPER': str(ROOT / 'runtime-update.py'),
            'ZUSE_LAUNCH_REPAIR_GATE_RECEIPT':str(root/'usr/local/share/zuse/runtime-launch-verified.json'),
            'ZUSE_LAUNCH_REPAIR_TASK_UID': uid, 'ZUSE_LAUNCH_REPAIR_TASK_GID': gid,
            'ZUSE_RUNTIME_UPDATE_DATA_DIR': str(self.updates), 'ZUSE_RUNTIME_UPDATE_STATE_DIR': str(self.state),
            'ZUSE_RUNTIME_UPDATE_RUNTIME_ROOT': str(self.runtime_root),
            'ZUSE_RUNTIME_UPDATE_INSTALLED': str(self.installed), 'ZUSE_RUNTIME_UPDATE_OWNER_UID': uid,
            'ZUSE_RUNTIME_UPDATE_TASK_UID': uid, 'ZUSE_RUNTIME_UPDATE_TASK_GID': gid,
        }

    def install(self, data):
        # A real swap protects the installed file with mode 0555. Reinstall
        # this owned fixture by replacement, without opening that file writable.
        replacement = self.installed.with_suffix('.fixture')
        replacement.write_bytes(data)
        replacement.chmod(0o755)
        replacement.replace(self.installed)

    def test_fixture_reinstall_replaces_a_read_only_runtime(self):
        self.installed.chmod(0o555)
        replacement = runtime('1.2.0')
        self.install(replacement)
        self.assertEqual(self.installed.read_bytes(), replacement)
        self.assertEqual(self.installed.stat().st_mode & 0o777, 0o755)

    def launch(self):
        self.launched.unlink(missing_ok=True)
        return subprocess.run(['bash', str(ROOT / 'launch-runtime.sh'), '--foreground'], env=self.env,
                              capture_output=True, text=True, timeout=30)

    def repair(self):
        result = subprocess.run([sys.executable, '-I', '-B', str(self.repair_script)], env=self.env,
                                capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def gate_fixture(self, store_new=True):
        installer = runpy.run_path(str(ROOT / 'runtime-gate-install.py'))
        current = (ROOT / 'harness-release.py').read_text()
        start, rest = current.split('# BEGIN verified-runtime-gate-v1')
        source, end = rest.split('# END verified-runtime-gate-v1')
        legacy = (start + end).replace(installer['CURRENT'], installer['LEGACY'])
        gate = self.root / 'usr/local/lib/zuse/harness-release.py'
        gate.parent.mkdir(parents=True)
        gate.write_text(legacy)
        self.env['ZUSE_HARNESS_RELEASE_TOOL'] = self.env['ZUSE_LAUNCH_REPAIR_GATE'] = str(gate)
        shutil.copyfile(ROOT / 'launch-runtime.sh', gate.with_name('launch-rust-runtime-core'))
        for path, fixture in [('libexec/zuse/runtime-update.py', ROOT / 'runtime-update.py'),
                              ('share/zuse/runtime-release-signing.pub', ROOT / 'launch-runtime.sh'),
                              ('bin/zuse-cloud-runtime', self.installed)]:
            dest = self.root / 'usr/local' / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(fixture, dest)
        stored = self.runtime_root / 'releases' / sha(self.new) / 'zuse-cloud-runtime'
        if store_new:
            stored.parent.mkdir(parents=True)
            stored.write_bytes(self.new)
        # Substitute fixture paths in the injected code, never via guest env.
        source = (source.strip().replace('/usr/local/bin/zuse-cloud-runtime', str(self.root / 'usr/local/bin/zuse-cloud-runtime'))
                  .replace('/opt/zuse/runtime/releases', str(self.runtime_root / 'releases'))
                  .replace('parent in path.parents:', f'parent in path.parents:\n            if parent == Path({str(self.root)!r}): break')
                  .replace('st_uid != 0', f'st_uid != {os.getuid()}')
                  .replace('st_uid == 0', f'st_uid == {os.getuid()}'))
        return installer,source,stored,gate

    def install_gate(self, installer, source):
        argv=[str(self.installed),'--workspace-id','workspace-fixture','--api-url','https://fixture.invalid','--generation','1','--storage-incarnation-id','disk','--data-dir',str(self.data),'--workspace-root',str(self.workspace)]
        with patch.dict(installer['install'].__globals__,running_launch=lambda:(argv,{})):
            installer['install'](source,self.root,os.getuid(),helper_source=(ROOT/'runtime-update.py').read_text(),
                harness_root=self.harness,pin=self.data/'cloud-harness-release.json')

    def test_upgrade_legacy_gate_then_cold_launch_verified_runtime(self):
        installer,source,stored,gate=self.gate_fixture()
        self.assertNotEqual(self.launch().returncode,0)
        for _ in range(2):
            self.install_gate(installer,source)
        pin = self.data / 'cloud-harness-release.json'
        before = pin.read_bytes()
        launched = self.launch()
        self.assertEqual(launched.returncode, 0, launched.stderr)
        self.assertTrue(self.launched.read_text().startswith('1.1.0 --workspace-id'))
        self.assertEqual(pin.read_bytes(), before)
        # A failed cold launch on a patched gate must retain rollback recovery.
        # Neither writable evidence nor an unverified binary with the same
        # --version output may satisfy the cross-version exception.
        stored.chmod(0o666)
        self.assertNotEqual(self.launch().returncode, 0)
        stored.chmod(0o555)
        self.install(self.new + b'# unverified\n')
        self.assertNotEqual(self.launch().returncode, 0)
        self.install(self.old)
        self.assertEqual(self.launch().returncode, 0)

    def real_swap(self):
        helper=runpy.run_path(str(ROOT/'runtime-update.py'))
        private=self.root/'signing.pem'
        subprocess.run(['openssl','genpkey','-algorithm','ed25519','-out',str(private)],check=True,capture_output=True)
        public=subprocess.check_output(['openssl','pkey','-in',str(private),'-pubout','-outform','DER'])[-32:]
        key=self.root/'usr/local/share/zuse/runtime-release-signing.pub'
        key.write_text(base64.b64encode(public).decode())
        self.env['ZUSE_RUNTIME_UPDATE_PUBLIC_KEY']=str(key)
        digest=sha(self.new)
        release=dict(sha256=digest,version='1.1.0',architecture=platform.machine(),storageFormats=['zuse-rust-engine-v1'])
        message=self.root/'signing-message';message.write_bytes(helper['signing_bytes'](release))
        signature=subprocess.check_output(['openssl','pkeyutl','-sign','-inkey',str(private),'-rawin','-in',str(message)])
        staged=self.updates/'staged'/digest;staged.mkdir(exist_ok=True)
        (staged/'zuse-cloud-runtime').write_bytes(self.new)
        (staged/'release.json').write_text(json.dumps(dict(release=release,signature=base64.b64encode(signature).decode(),updateId='real-swap')))
        self.install(self.old)
        for action in ('prepare','commit'):
            result=subprocess.run([sys.executable,'-I','-B',str(ROOT/'runtime-update.py'),action,digest,'real-swap'],env=self.env,capture_output=True,text=True)
            self.assertEqual(result.returncode,0,result.stdout+result.stderr)
            if action=='prepare':self.assertEqual(self.installed.read_bytes(),self.old)
        self.assertEqual(self.installed.read_bytes(),self.new)

    def test_old_base_bootstrap_real_swap_and_cold_launch(self):
        installer,source,stored,gate=self.gate_fixture(store_new=False)
        self.install(self.old)
        previous_umask=os.umask(0o077)
        try:self.install_gate(installer,source)
        finally:os.umask(previous_umask)
        self.assertEqual((self.runtime_root/'releases').stat().st_mode & 0o055,0o055)
        self.assertTrue((self.runtime_root/'releases'/sha(self.old)/'zuse-cloud-runtime').is_file())
        self.real_swap()
        result=self.launch()
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertTrue(self.launched.read_text().startswith('1.1.0 --workspace-id'))

    def test_unpatched_base_real_swap_cold_failure_restores_previous(self):
        self.gate_fixture(store_new=False)
        self.real_swap()
        self.assertNotEqual(self.launch().returncode,0)
        self.assertEqual(self.repair()['outcome'],'rolled-back')
        self.assertEqual(self.launch().returncode,0)

    def test_failed_cold_launch_on_patched_base_restores_previous(self):
        installer,source,stored,gate=self.gate_fixture(store_new=False)
        self.install(self.old);self.install_gate(installer,source)
        self.real_swap()
        self.env['ZUSE_TEST_FAIL_LAUNCH']='1'
        self.assertNotEqual(self.launch().returncode,0)
        self.assertEqual(self.repair()['outcome'],'rolled-back')
        self.env.pop('ZUSE_TEST_FAIL_LAUNCH')
        self.assertEqual(self.launch().returncode,0)

    def test_second_update_failed_cold_launch_restores_verified_previous(self):
        installer,source,stored,gate=self.gate_fixture(store_new=False)
        self.install(self.old);self.install_gate(installer,source)
        self.real_swap()
        (self.updates/'healthy.json').write_text(json.dumps({'sha256':sha(self.new),'updateId':'real-swap'}))
        self.old,self.new=self.new,runtime('1.2.0')
        self.real_swap()
        self.env['ZUSE_TEST_FAIL_LAUNCH']='1'
        self.assertNotEqual(self.launch().returncode,0)
        self.assertEqual(self.repair()['outcome'],'rolled-back')
        self.env.pop('ZUSE_TEST_FAIL_LAUNCH')
        result=self.launch()
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertTrue(self.launched.read_text().startswith('1.1.0 --workspace-id'))

    def test_failed_candidate_verification_preserves_previous_and_old_gate(self):
        installer,source,stored,gate=self.gate_fixture(store_new=False)
        self.install(self.old)
        before=gate.read_bytes();previous=(self.runtime_root/'previous').read_bytes()
        with self.assertRaises(ValueError):
            self.install_gate(installer,'def verified_runtime(args): return False')
        self.assertEqual(gate.read_bytes(),before)
        self.assertEqual((self.runtime_root/'previous').read_bytes(),previous)
        self.assertFalse((self.root/'usr/local/share/zuse/runtime-launch-verified.json').exists())

    def test_unverified_patch_marker_cannot_disable_cold_launch_rollback(self):
        gate = self.root / 'unverified-gate.py'
        gate.write_text('# and not verified_runtime(args):\n')
        self.env['ZUSE_LAUNCH_REPAIR_GATE'] = str(gate)
        self.assertEqual(self.repair()['outcome'], 'rolled-back')
        self.assertEqual(self.launch().returncode, 0)
        self.assertEqual(sha(self.installed.read_bytes()), sha(self.old))

    def test_an_incompatible_in_place_update_is_rolled_back_and_launches(self):
        # The repro: the committed update reports a version the gate refuses,
        # so every cold launch fails before the runtime starts.
        refused = self.launch()
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn('harness release failed: ValueError', refused.stderr)
        self.assertFalse(self.launched.exists())

        repaired = self.repair()
        self.assertEqual(repaired['outcome'], 'rolled-back', repaired)
        self.assertEqual((repaired['fromVersion'], repaired['toVersion']), ('1.1.0', '1.0.0'))
        self.assertEqual(sha(self.installed.read_bytes()), sha(self.old))
        result = json.loads((self.state / 'result.json').read_text())
        self.assertEqual((result['outcome'], result['updateId']), ('rolled-back', 'update-1'))
        self.assertEqual(json.loads((self.state / 'journal.json').read_text())['phase'], 'rolled-back')
        # The staged release is gone (the next start would install it again)
        # and the request was consumed.
        self.assertEqual(list((self.updates / 'staged').iterdir()), [])
        self.assertFalse((self.updates / 'rollback.json').exists())

        launched = self.launch()
        self.assertEqual(launched.returncode, 0, launched.stderr)
        self.assertTrue(self.launched.read_text().startswith('1.0.0 --workspace-id workspace-fixture'))

        # Run again: nothing left to repair, nothing touched.
        self.assertEqual(self.repair(), {'outcome': 'not-applicable', 'code': 'runtime_update_not_committed'})

    def test_failed_same_version_rebuild_cold_launch_rolls_back(self):
        compatible=runtime('1.0.0')+b'# rebuild\n'
        self.install(compatible)
        self.journal['sha256']=sha(compatible)
        (self.state/'journal.json').write_bytes(canonical(self.journal))
        self.assertEqual(self.repair()['outcome'],'rolled-back')
        self.assertEqual(self.installed.read_bytes(),self.old)

    def test_nothing_is_touched_unless_the_update_is_the_cause(self):
        def unchanged():
            self.assertEqual(sha(self.installed.read_bytes()), expected)
            self.assertEqual(len(list((self.updates / 'staged').iterdir())), 1)
            self.assertFalse((self.updates / 'rollback.json').exists())
            self.assertFalse((self.state / 'result.json').exists())

        compatible = runtime('1.0.0') + b'# rebuild\n'
        self.install(compatible)
        expected=sha(compatible)
        # The installed binary is not the committed release.
        self.journal['sha256'] = sha(self.new)
        (self.state / 'journal.json').write_bytes(canonical(self.journal))
        self.assertEqual(self.repair(), {'outcome': 'not-applicable', 'code': 'runtime_update_not_installed'})
        unchanged()

        # The previous binary would be refused too.
        self.install(self.new)
        expected = sha(self.new)
        previous = runtime('0.9.0')
        (self.runtime_root / 'previous').chmod(0o755)
        (self.runtime_root / 'previous').write_bytes(previous)
        self.journal['previousSha256'] = sha(previous)
        (self.state / 'journal.json').write_bytes(canonical(self.journal))
        self.assertEqual(self.repair(), {'outcome': 'not-applicable', 'code': 'previous_runtime_unlaunchable'})
        unchanged()

        # No pinned harness release: nothing to compare with.
        (self.data / 'cloud-harness-release.json').unlink()
        self.assertEqual(self.repair(), {'outcome': 'not-applicable', 'code': 'harness_release_unknown'})
        unchanged()

        # No committed update at all.
        (self.state / 'journal.json').unlink()
        self.assertEqual(self.repair(), {'outcome': 'not-applicable', 'code': 'runtime_update_not_committed'})
        unchanged()

    def test_the_server_sends_the_exact_script(self):
        source = (Path(__file__).resolve().parents[3] / 'crates/cloud/src/runtime/launch_repair.rs').read_text()
        self.assertIn('include_str!("../../../../infra/cloud/runtime-update-launch-repair.py")', source)
        self.assertTrue(shutil.which('python3'))


if __name__ == '__main__':
    unittest.main()
