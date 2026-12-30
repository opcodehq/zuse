#!/usr/bin/env python3
"""Write the Homebrew, winget and AUR definitions of a published release.

Everything that changes between releases comes from the release's own
SHA256SUMS: the version, the file names and their checksums. A package manager
is left out while the release lacks one of its files, so a platform that failed
to build never produces a definition that cannot be installed."""
import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re
import subprocess
import tempfile

from distribution import DESCRIPTION, HOMEPAGE, LICENSE, REPOSITORY, ROOT, SUMMARY, release_version

HOMEBREW_TAP = 'opcodehq/tap'
WINGET_ID = 'OpcodeHQ.Zuse'
AUR_PACKAGE = 'zuse-bin'
NPM_PACKAGE = 'zusehq'
CLI_TARGETS = (
    ('linux-x86_64', '.tar.gz'),
    ('linux-aarch64', '.tar.gz'),
    ('macos-aarch64', '.tar.gz'),
    ('macos-x86_64', '.tar.gz'),
    ('windows-x86_64', '.zip'),
)
# What people type. The install page repeats these.
INSTALL = {
    'homebrew': f'brew install --cask {HOMEBREW_TAP}/zuse',
    'winget': f'winget install {WINGET_ID}',
    'aur': f'yay -S {AUR_PACKAGE}',
    'npm': f'npm install -g {NPM_PACKAGE}',
}
# AppId in dist/windows/zuse.iss, plus Inno Setup's suffix. winget finds an
# installed copy by it.
WINDOWS_PRODUCT_CODE = '{9F205C0E-713D-4D26-8F91-835151E78F9A}_is1'


@dataclass(frozen=True)
class Release:
    version: str
    checksums: dict

    def file(self, suffix):
        """The download URL and SHA-256 of `zuse-VERSION-<suffix>`."""
        name = f'zuse-{self.version}-{suffix}'
        return f'https://github.com/{REPOSITORY}/releases/download/v{self.version}/{name}', self.checksums[name]


def read_release(tag, checksums):
    entries = {}
    for line in checksums.splitlines():
        digest, _, name = line.partition(' ')
        name = name.strip().lstrip('*')
        if not re.fullmatch('[0-9a-f]{64}', digest) or not name or name in entries:
            raise ValueError(f'Invalid checksum line: {line}')
        entries[name] = digest
    return Release(release_version(tag), entries)


def homebrew(release):
    # The version is interpolated, so `brew bump-cask-pr` and livecheck work.
    url = release.file('macos-aarch64.dmg')[0].replace(release.version, '#{version}').replace('aarch64', '#{arch}')
    return {'Casks/zuse.rb': f'''cask "zuse" do
  arch arm: "aarch64", intel: "x86_64"

  version "{release.version}"
  sha256 arm:   "{release.file('macos-aarch64.dmg')[1]}",
         intel: "{release.file('macos-x86_64.dmg')[1]}"

  url "{url}"
  name "Zuse"
  desc "{SUMMARY}"
  homepage "{HOMEPAGE}/"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on macos: :monterey

  app "Zuse.app"
  command_wrapper "zuse",
                  executable: "#{{appdir}}/Zuse.app/Contents/MacOS/zuse"

  uninstall quit: "sh.zuse.app"

  zap launchctl: "sh.zuse.app",
      trash:     [
        "~/.zuse-native",
        "~/Library/LaunchAgents/sh.zuse.app.plist",
      ]

  caveats <<~EOS
    Zuse updates itself. `brew upgrade` works too.

    If you run Zuse in the background, stop that before you uninstall:
      zuse daemon uninstall
  EOS
end
'''}


def winget(release):
    url, digest = release.file('windows-x86_64-setup.exe')
    def manifest(kind, body):
        return (f'# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.1.10.0.schema.json\n\n'
                f'PackageIdentifier: {WINGET_ID}\nPackageVersion: {release.version}\n{body}'
                f'ManifestType: {kind}\nManifestVersion: 1.10.0\n')
    publisher, package = WINGET_ID.split('.')
    folder = f'manifests/{publisher[0].lower()}/{publisher}/{package}/{release.version}/{WINGET_ID}'
    return {
        f'{folder}.yaml': manifest('version', 'DefaultLocale: en-US\n'),
        f'{folder}.locale.en-US.yaml': manifest('defaultLocale', f'''PackageLocale: en-US
Publisher: {publisher}
PublisherUrl: https://github.com/{REPOSITORY.split('/')[0]}
PublisherSupportUrl: https://github.com/{REPOSITORY}/issues
PackageName: {package}
PackageUrl: {HOMEPAGE}
License: {LICENSE}
LicenseUrl: https://github.com/{REPOSITORY}/blob/v{release.version}/LICENSE
ShortDescription: {SUMMARY}
Description: {DESCRIPTION}
Moniker: zuse
Tags:
- ai
- claude
- codex
- coding-agents
- developer-tools
ReleaseNotesUrl: https://github.com/{REPOSITORY}/releases/tag/v{release.version}
'''),
        f'{folder}.installer.yaml': manifest('installer', f'''InstallerType: inno
Scope: user
UpgradeBehavior: install
Protocols:
- zuse
ProductCode: '{WINDOWS_PRODUCT_CODE}'
Dependencies:
  PackageDependencies:
  - PackageIdentifier: Microsoft.VCRedist.2015+.x64
  - PackageIdentifier: Microsoft.EdgeWebView2Runtime
Installers:
- Architecture: x64
  InstallerUrl: {url}
  InstallerSha256: {digest.upper()}
'''),
    }


def aur(release):
    # The .deb already holds the finished system layout: /opt/zuse, the
    # commands, the desktop entry and the icon.
    url = release.file('linux-x86_64.deb')[0].replace(release.version, '${pkgver}')
    return {'PKGBUILD': f'''# Maintainer: OpcodeHQ <https://github.com/opcodehq>
# Generated by scripts/package_managers.py in https://github.com/{REPOSITORY}
pkgname={AUR_PACKAGE}
pkgver={release.version}
pkgrel=1
pkgdesc='{SUMMARY}'
arch=('x86_64' 'aarch64')
url='{HOMEPAGE}'
license=('{LICENSE}')
depends=(
  'alsa-lib'
  'fontconfig'
  'freetype2'
  'glibc'
  'hicolor-icon-theme'
  'json-glib'
  'libgcc'
  'libstdc++'
  'libxcb'
  'libxkbcommon'
  'libxkbcommon-x11'
  'openssl'
  'vulkan-icd-loader'
  'wayland'
  'webkit2gtk-4.1'
)
optdepends=('nodejs: run agents that need the SDK transport')
provides=('zuse')
# zuse-git is an unrelated program that also installs /usr/bin/zuse.
conflicts=('zuse' 'zuse-git')
options=('!debug' '!strip')
source_x86_64=("{url}")
source_aarch64=("{url.replace('x86_64', 'aarch64')}")
sha256sums_x86_64=('{release.file('linux-x86_64.deb')[1]}')
sha256sums_aarch64=('{release.file('linux-aarch64.deb')[1]}')

package() {{
  bsdtar -xf data.tar.gz -C "$pkgdir"
  # The per-user installer; pacman does its job here.
  rm "$pkgdir/opt/zuse/install.py"
}}
'''}


def npm(release):
    files = {}
    for target, extension in CLI_TARGETS:
        archive = f'zuse-cli-{release.version}-{target}{extension}'
        if archive in release.checksums:
            files[target] = {'archive': archive, 'sha256': release.checksums[archive]}
    if not files:
        raise KeyError(f'zuse-cli-{release.version}-*')
    source = ROOT / 'packages/cli'
    package = json.loads((source / 'package.json').read_text())
    package['name'] = NPM_PACKAGE
    package['version'] = release.version
    metadata = {
        'version': release.version,
        'repository': REPOSITORY,
        'files': files,
    }
    output = {
        'package.json': json.dumps(package, indent=2) + '\n',
        'release.json': json.dumps(metadata, indent=2) + '\n',
        'LICENSE': (ROOT / 'LICENSE').read_text(),
    }
    for relative in ('README.md', 'bin/zuse.mjs', 'bin/postinstall.mjs', 'lib/install.mjs', 'lib/extract.mjs'):
        output[relative] = (source / relative).read_text()
    return output


PACKAGE_MANAGERS = {'homebrew': homebrew, 'winget': winget, 'aur': aur, 'npm': npm}


def write_definitions(release, output):
    """Write each package manager's files under `output/<name>` and return the
    names written, skipping those whose files the release does not hold yet."""
    written = []
    for name, render in PACKAGE_MANAGERS.items():
        try:
            files = render(release)
        except KeyError as missing:
            print(f'Skipping {name}: the release has no {missing.args[0]}')
            continue
        for relative, text in files.items():
            path = output / name / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
            if relative.startswith('bin/') and relative.endswith('.mjs'):
                path.chmod(0o755)
        written.append(name)
    return written


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('tag', help='Published stable release, such as v0.30.2')
    parser.add_argument('output', type=Path)
    parser.add_argument('--github-output', type=Path, help='Append `<name>=true` for each definition written')
    args = parser.parse_args()
    if '-' in release_version(args.tag):
        raise SystemExit('Package managers carry stable releases only')
    with tempfile.TemporaryDirectory(prefix='zuse-packages-') as temporary:
        subprocess.run(['gh', 'release', 'download', args.tag, '-R', REPOSITORY,
                        '--pattern', 'SHA256SUMS', '--pattern', 'SHA256SUMS.cli', '--dir', temporary], check=True)
        combined = (Path(temporary) / 'SHA256SUMS').read_text()
        cli_sums = Path(temporary) / 'SHA256SUMS.cli'
        if cli_sums.is_file():
            combined = combined.rstrip('\n') + '\n' + cli_sums.read_text()
        release = read_release(args.tag, combined)
    written = write_definitions(release, args.output)
    if not written:
        raise SystemExit(f'{args.tag} has no package that can be described')
    if args.github_output:
        with args.github_output.open('a') as stream:
            stream.write(''.join(f'{name}=true\n' for name in written))


if __name__ == '__main__':
    main()
