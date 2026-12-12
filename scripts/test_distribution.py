"""Observable archive verification, native layout and terminal installation contracts."""
import hashlib
from contextlib import chdir
import io
import json
import os
import platform
from pathlib import Path
import tarfile
import subprocess
import sys
import types
import unittest
from unittest.mock import patch

import distribution
import publish_distributions
import test_package as fixtures


def bootstrap_module():
    source = Path(__file__).with_name('install.sh').read_text().split("<<'PY'\n", 1)[1].rsplit('\nPY\n', 1)[0]
    module = types.ModuleType('installer_bootstrap')
    exec(compile(source, 'install.sh', 'exec'), module.__dict__)
    return module


class DistributionTests(unittest.TestCase):
    def setUp(self):
        self.fixture = fixtures.PackagingTests()
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)
        self.fixture.destination = self.fixture.root / 'zuse-0.25.0-linux-x86_64'
        self.fixture.assemble()
        self.package = self.fixture.destination
        self.archive = self.fixture.root / (self.package.name + '.tar.gz')
        self.write_archive()
        self.checksums = self.fixture.root / 'SHA256SUMS'
        self.checksums.write_text(hashlib.sha256(self.archive.read_bytes()).hexdigest() + '  ' + self.archive.name + '\n')
        for name, value in (('system', 'Linux'), ('machine', 'x86_64')):
            patcher = patch.object(platform, name, return_value=value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def write_archive(self):
        with tarfile.open(self.archive, 'w:gz') as bundle:
            bundle.add(self.package, arcname=self.package.name)

    def test_tampered_file_is_rejected_even_in_a_readable_archive(self):
        (self.package / 'libexec/web/app.js').write_text('tampered')
        self.write_archive()
        target = self.fixture.root / 'unpacked'
        target.mkdir()
        with self.assertRaisesRegex(ValueError, 'Package checksum'):
            distribution.unpack(self.archive, target)

    def test_traversal_and_links_are_rejected(self):
        for index, (name, link) in enumerate((('../escape', False), ('package/link', True), ('C:/escape', False), ('package/C:/escape', False), ('package/file:stream', False), ('package/NUL', False))):
            with self.subTest(name=name), tarfile.open(self.archive, 'w:gz') as bundle:
                member = tarfile.TarInfo(name)
                if link:
                    member.type = tarfile.SYMTYPE
                    member.linkname = '/etc/passwd'
                bundle.addfile(member, io.BytesIO())
            target = self.fixture.root / f'unpacked-{index}'
            target.mkdir()
            with self.assertRaises(ValueError):
                distribution.unpack(self.archive, target)
        self.assertFalse((self.fixture.root / 'escape').exists())

    def test_terminal_install_and_uninstall_preserve_profiles(self):
        bootstrap = bootstrap_module()
        data, bin_dir = self.fixture.root / 'user data', self.fixture.root / 'user bin'
        profile = self.fixture.root / 'profile'
        profile.mkdir()
        (profile / 'keep').write_text('conversation')
        def download(url):
            return self.checksums.read_bytes() if url.endswith('SHA256SUMS') else self.archive.read_bytes()
        with patch.dict(os.environ, XDG_DATA_HOME=str(data), ZUSE_BIN_HOME=str(bin_dir), ZUSE_DATA_DIR=str(profile)):
            bootstrap.install('0.25.0', download)
            installed = (bin_dir / 'zuse').resolve()
            self.assertTrue(installed.is_file())
            self.assertTrue((bin_dir / 'zuse-server').is_symlink())
            bootstrap.uninstall()
        self.assertFalse((bin_dir / 'zuse').exists())
        self.assertTrue(installed.is_file())
        self.assertEqual((profile / 'keep').read_text(), 'conversation')

    def test_terminal_install_rejects_bad_checksum_without_executing_anything(self):
        bootstrap = bootstrap_module()
        with patch.object(bootstrap.subprocess, 'run') as run:
            with self.assertRaisesRegex(ValueError, 'checksum'):
                bootstrap.install('0.25.0', lambda url: self.checksums.read_bytes() if url.endswith('SHA256SUMS') else b'bad archive')
            run.assert_not_called()

    def test_cached_native_inputs_must_match_a_clean_release_tag(self):
        prepare = fixtures.load('prepare_distribution', 'prepare-distribution.py')
        revision = 'a' * 40
        manifest_path = self.package / 'manifest.json'
        manifest = json.loads(manifest_path.read_text())
        manifest['provenance'] = {'source_revision': revision, 'working_tree_dirty': False}
        manifest_path.write_text(json.dumps(manifest))
        self.write_archive()
        incoming = self.fixture.root / 'incoming'
        incoming.mkdir()
        cached = incoming / self.archive.name
        cached.write_bytes(self.archive.read_bytes())
        checksums = incoming / 'SHA256SUMS'
        checksums.write_text(hashlib.sha256(cached.read_bytes()).hexdigest() + '  ' + cached.name + '\n')
        output = self.fixture.root / 'outputs'
        argv = ['prepare-distribution.py', '--tag', 'v0.25.0', '--platform', 'linux', '--arch', 'x86_64', '--cached']
        with chdir(self.fixture.root), patch.dict(os.environ, GITHUB_OUTPUT=str(output)), patch.object(sys, 'argv', argv), \
                patch.object(prepare.subprocess, 'check_output', return_value=revision + '\n'):
            prepare.main()
            self.assertIn('found=true', output.read_text())
            self.assertIn('filename=zuse-0.25.0-linux-x86_64.tar.gz', output.read_text())
            with patch.object(prepare.subprocess, 'check_output', return_value='b' * 40 + '\n'), \
                    self.assertRaisesRegex(ValueError, 'clean immutable release tag'):
                prepare.main()

    def test_checksum_lists_work_with_older_updaters_and_keep_cli_downloads_verified(self):
        output = self.fixture.root / 'checksums'
        output.mkdir()
        names = ['zuse-0.26.1-macos-aarch64.tar.gz', 'zuse-0.26.1-linux-x86_64.tar.gz',
                 'zuse-cli-0.26.1-linux-x86_64.tar.gz', 'install.sh']
        for name in names:
            (output / name).write_bytes(name.encode())
        paths = publish_distributions.write_release_checksums(output)
        self.assertEqual(paths[-1].name, 'SHA256SUMS')
        verified = set()
        for path in paths:
            for line in path.read_text().splitlines():
                digest, name = line.split()
                self.assertEqual(digest, hashlib.sha256((output / name).read_bytes()).hexdigest())
                verified.add(name)
        self.assertEqual(verified, set(names))
        # This is how the already-released updater derives the app version.
        versions = set()
        for line in (output / 'SHA256SUMS').read_text().splitlines():
            _, name = line.split()
            if name.startswith('zuse-'):
                rest = name.removeprefix('zuse-')
                for target in ('-macos-', '-linux-', '-windows-'):
                    if target in rest:
                        versions.add(rest.split(target, 1)[0])
        self.assertEqual(versions, {'0.26.1'})
        self.assertIn('zuse-cli-', (output / 'SHA256SUMS.cli').read_text())

    def test_publishing_keeps_existing_bytes_and_commits_checksums_last(self):
        old_name = 'zuse-0.25.0-linux-x86_64.tar.gz'
        new_name = 'zuse-0.25.0-linux-x86_64.deb'
        for interrupted, fail_upload in ((False, False), (True, False), (False, True)):
            with self.subTest(interrupted=interrupted, fail_upload=fail_upload):
                assets = {old_name: b'original archive', 'install.sh': b'old installer', 'zuse-cli-0.25.0-linux-x86_64.tar.gz': b'cli archive'}
                sums = ''.join(f'{hashlib.sha256(data).hexdigest()}  {name}\n' for name, data in sorted(assets.items())).encode()
                assets['SHA256SUMS'] = sums
                if interrupted:
                    assets[new_name] = b'previously uploaded package'
                    cli_name = 'zuse-cli-0.25.0-linux-x86_64.tar.gz'
                    assets['SHA256SUMS.cli'] = f'{hashlib.sha256(assets[cli_name]).hexdigest()}  {cli_name}\n'.encode()
                output = self.fixture.root / f'publish-{interrupted}-{fail_upload}'
                output.mkdir()
                (output / old_name).write_bytes(b'resigned archive must not replace original')
                (output / new_name).write_bytes(b'new package')
                (output / 'install.sh').write_bytes(b'new installer')
                uploads = []
                def command(action, tag, *args):
                    if action == 'view':
                        return json.dumps({'assets': [{'name': name} for name in assets]})
                    if action == 'download':
                        name = args[args.index('--pattern') + 1]
                        destination = Path(args[args.index('--dir') + 1]) / name
                        destination.write_bytes(assets[name])
                    elif action == 'upload':
                        path = Path(args[0])
                        if fail_upload and path.name == new_name:
                            raise OSError('Upload interrupted')
                        if path.name in assets:
                            self.assertIn('--clobber', args)
                            self.assertIn(path.name, ('install.sh', 'SHA256SUMS', 'SHA256SUMS.cli'))
                        uploads.append(path.name)
                        assets[path.name] = path.read_bytes()
                    else:
                        self.fail('Unexpected release operation')
                    return ''
                if fail_upload:
                    with self.assertRaisesRegex(OSError, 'Upload interrupted'):
                        publish_distributions.publish('v0.25.0', output, command)
                    self.assertEqual(assets['SHA256SUMS'], sums)
                    self.assertEqual(assets['install.sh'], b'old installer')
                else:
                    publish_distributions.publish('v0.25.0', output, command)
                    self.assertEqual(uploads[-1], 'SHA256SUMS')
                    self.assertEqual(assets['install.sh'], b'new installer')
                    for checksum_file in ('SHA256SUMS', 'SHA256SUMS.cli'):
                        for line in assets[checksum_file].decode().splitlines():
                            digest, name = line.split()
                            self.assertEqual(digest, hashlib.sha256(assets[name]).hexdigest())
                    publish_distributions.publish('v0.25.0', output, command)
                    self.assertEqual(uploads[-1], 'SHA256SUMS')
                self.assertEqual(assets[old_name], b'original archive')


if __name__ == '__main__':
    unittest.main()
