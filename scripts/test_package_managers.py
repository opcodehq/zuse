"""Package definitions name exactly the files and checksums of their release."""
import json
from pathlib import Path
import re
import tempfile
import unittest

import package_managers as packages
import publish_distributions as publishing

VERSION = '1.2.3'
ROOT = Path(__file__).resolve().parent.parent
# Every download a release holds, each with its own digest.
CHECKSUMS = {name: f'{index:064x}' for index, name in enumerate(
    sorted(name for target in publishing.PLATFORMS for name in publishing.platform_assets(VERSION, target, cli=True)), 1)}


def release(without=()):
    lines = publishing.checksum_lines({name: digest for name, digest in CHECKSUMS.items()
                                       if not name.endswith(tuple(without))} if without else CHECKSUMS)
    return packages.read_release('v' + VERSION, lines)


class Definitions(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.output = Path(temporary.name)

    def text(self, name):
        return ''.join(path.read_text() for path in sorted((self.output / name).rglob('*')) if path.is_file())

    def test_each_definition_downloads_released_files_with_their_checksums(self):
        self.assertEqual(packages.write_definitions(release(), self.output), ['homebrew', 'winget', 'aur', 'npm'])
        expected = {
            'homebrew': ['macos-aarch64.dmg', 'macos-x86_64.dmg'],
            'winget': ['windows-x86_64-setup.exe'],
            'aur': ['linux-x86_64.deb', 'linux-aarch64.deb'],
        }
        for name, files in expected.items():
            text = self.text(name)
            digests = {digest.lower() for digest in re.findall(r'\b[0-9a-fA-F]{64}\b', text)}
            self.assertEqual(digests, {CHECKSUMS[f'zuse-{VERSION}-{file}'] for file in files}, name)
            self.assertIn(VERSION, text)
            base = 'https://github.com/opcodehq/zuse/releases/download/v'
            resolved = text.replace('#{version}', VERSION).replace('${pkgver}', VERSION)
            for file in files:
                urls = [resolved.replace('#{arch}', arch) for arch in ('aarch64', 'x86_64')]
                self.assertTrue(any(f'{base}{VERSION}/zuse-{VERSION}-{file}' in text for text in urls), file)

        npm_pkg = json.loads((self.output / 'npm/package.json').read_text())
        self.assertEqual(npm_pkg['name'], packages.NPM_PACKAGE)
        self.assertEqual(npm_pkg['version'], VERSION)
        npm_release = json.loads((self.output / 'npm/release.json').read_text())
        self.assertEqual(npm_release['version'], VERSION)
        self.assertEqual(
            {entry['archive']: entry['sha256'] for entry in npm_release['files'].values()},
            {name: digest for name, digest in CHECKSUMS.items() if name.startswith('zuse-cli-')},
        )

    def test_a_missing_platform_holds_back_only_its_own_package_manager(self):
        written = packages.write_definitions(release(without=['macos-x86_64.dmg']), self.output)
        self.assertEqual(written, ['winget', 'aur', 'npm'])
        self.assertFalse((self.output / 'homebrew').exists())

    def test_npm_is_skipped_when_no_cli_archives_exist(self):
        no_cli = publishing.checksum_lines({name: digest for name, digest in CHECKSUMS.items()
                                            if not name.startswith('zuse-cli-')})
        written = packages.write_definitions(packages.read_release('v' + VERSION, no_cli), self.output)
        self.assertEqual(written, ['homebrew', 'winget', 'aur'])
        self.assertFalse((self.output / 'npm').exists())

    def test_a_malformed_checksum_list_is_refused(self):
        for lines in ('abc  zuse-1.2.3-linux-x86_64.deb\n', '0' * 64 + '\n'):
            with self.assertRaises(ValueError):
                packages.read_release('v1.2.3', lines)

    def test_the_app_the_installer_and_the_docs_name_the_same_packages(self):
        app = (ROOT / 'crates/update/src/package_manager.rs').read_text()
        self.assertIn(f'yay -Syu {packages.AUR_PACKAGE}"', app)
        self.assertIn(f'npm install -g {packages.NPM_PACKAGE}@latest"', app)
        setup = (ROOT / 'dist/windows/zuse.iss').read_text()
        self.assertIn('AppId={' + packages.WINDOWS_PRODUCT_CODE.removesuffix('_is1'), setup)
        docs = (ROOT / 'apps/docs/content/docs/start/install.mdx').read_text()
        for command in packages.INSTALL.values():
            self.assertIn(command, docs)


if __name__ == '__main__':
    unittest.main()
