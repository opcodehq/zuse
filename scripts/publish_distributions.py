#!/usr/bin/env python3
"""Add platforms' downloads to a release, then rebuild its checksum lists.

Each platform publishes on its own as soon as it is ready. Versioned files are
uploaded before the checksum lists, and names that already exist keep their
published bytes. The lists are rebuilt from the release's own asset list and
checked again after every write, so publishers for different platforms that
finish together converge on lists naming exactly the files the release holds.
A list therefore never names a file that is not downloadable yet."""
import argparse
import hashlib
import json
from pathlib import Path
import random
import re
import subprocess
import tempfile
import time

from distribution import REPOSITORY, release_version

CHECKSUM_FILES = {"SHA256SUMS", "SHA256SUMS.cli"}
# Every release ships these formats per platform, plus the standalone CLI archive.
PLATFORMS = {
    'linux-x86_64': ('.tar.gz', '.deb', '.rpm'),
    'linux-aarch64': ('.tar.gz', '.deb', '.rpm'),
    'macos-aarch64': ('.tar.gz', '.dmg'),
    'macos-x86_64': ('.tar.gz', '.dmg'),
    'windows-x86_64': ('.zip', '-setup.exe'),
}


def gh(*arguments):
    return subprocess.check_output(['gh', 'release', *arguments, '-R', REPOSITORY], text=True)


def platform_assets(version, target, cli=False):
    names = {f'zuse-{version}-{target}{suffix}' for suffix in PLATFORMS[target]}
    if cli:
        names.add(f'zuse-cli-{version}-{target}' + ('.zip' if target.startswith('windows-') else '.tar.gz'))
    return names


def asset_target(version, name):
    """The platform a versioned download belongs to; rejects other versions."""
    for prefix in (f'zuse-{version}-', f'zuse-cli-{version}-'):
        if name.startswith(prefix):
            rest = name[len(prefix):]
            for target in PLATFORMS:
                if rest.startswith(target) and rest[len(target):len(target) + 1] in ('.', '-'):
                    return target
    raise ValueError(f'Unexpected release asset: {name}')


def missing_assets(tag, names, targets=None, cli=False):
    """Name what `names` lacks for `targets` (default: every platform)."""
    version = release_version(tag)
    required = {'install.sh'}
    for target in PLATFORMS if targets is None else targets:
        required |= platform_assets(version, target, cli)
    return sorted(required - set(names))


def require_complete(tag, names, targets=None, cli=False):
    missing = missing_assets(tag, names, targets, cli)
    if missing:
        raise ValueError('Release is missing: ' + ', '.join(missing))


def complete_platforms(tag, names):
    """Platforms whose every app format and CLI archive is among `names`."""
    version = release_version(tag)
    return [target for target in PLATFORMS if platform_assets(version, target, cli=True) <= set(names)]


def checksum_lines(checksums):
    return ''.join(f'{digest}  {name}\n' for name, digest in sorted(checksums.items()))


def split_checksums(checksums):
    """Older app updaters interpret every zuse-* name as an app version.
    Keep CLI hashes separate while verifying every published download."""
    cli = {name: digest for name, digest in checksums.items() if name.startswith('zuse-cli-')}
    app = {name: digest for name, digest in checksums.items() if name not in cli}
    return {'SHA256SUMS.cli': checksum_lines(cli)} if cli else {}, {'SHA256SUMS': checksum_lines(app)}


def write_release_checksums(output, checksums=None):
    if checksums is None:
        checksums = {path.name: hashlib.sha256(path.read_bytes()).hexdigest()
                     for path in output.iterdir()
                     if path.is_file() and (path.name.startswith('zuse-') or path.name == 'install.sh')}
    files = []
    for lists in split_checksums(checksums):
        for name, text in lists.items():
            path = output / name
            path.write_text(text)
            files.append(path)
    return files


def release_assets(tag, command):
    """Fully uploaded assets by name. Interrupted uploads are not downloadable."""
    assets = json.loads(command('view', tag, '--json', 'assets'))['assets']
    return {asset['name']: asset for asset in assets if asset.get('state', 'uploaded') == 'uploaded'}


def asset_digest(asset):
    digest = (asset or {}).get('digest') or ''
    value = digest.removeprefix('sha256:')
    return value if digest.startswith('sha256:') and re.fullmatch('[0-9a-f]{64}', value) else None


def hash_asset(tag, name, asset, command, downloaded):
    """GitHub's digest of an asset, or the hash of its bytes when it has none."""
    digest = asset_digest(asset)
    if digest is None:
        key = (name, asset.get('id'), asset.get('updatedAt'))
        if key not in downloaded:
            with tempfile.TemporaryDirectory(prefix='zuse-published-') as temporary:
                command('download', tag, '--pattern', name, '--dir', temporary)
                downloaded[key] = hashlib.sha256((Path(temporary) / name).read_bytes()).hexdigest()
        digest = downloaded[key]
    return digest


def published_checksums(tag, assets, command, downloaded):
    """Hash every published download."""
    checksums = {}
    for name, asset in sorted(assets.items()):
        if name in CHECKSUM_FILES:
            continue
        if name != 'install.sh' and not re.fullmatch(r'zuse-[0-9A-Za-z._-]+', name):
            raise ValueError(f'Unexpected published asset name: {name}')
        checksums[name] = hash_asset(tag, name, asset, command, downloaded)
    return checksums


def sync_checksums(tag, command=gh, attempts=10, sleep=time.sleep):
    """Rewrite the checksum lists until they match the release's assets.

    Another platform may upload, or rewrite the lists, at the same time. Every
    pass reads the assets again after writing, so whichever publisher writes
    last also sees every file uploaded before it and corrects the lists."""
    downloaded = {}
    with tempfile.TemporaryDirectory(prefix='zuse-checksums-') as temporary:
        for attempt in range(1, attempts + 1):
            assets = release_assets(tag, command)
            checksums = published_checksums(tag, assets, command, downloaded)
            stale = []
            for lists in split_checksums(checksums):
                for name, text in lists.items():
                    current = assets.get(name) and hash_asset(tag, name, assets[name], command, downloaded)
                    if current != hashlib.sha256(text.encode()).hexdigest():
                        path = Path(temporary) / name
                        path.write_text(text)
                        stale.append(path)
            if not stale:
                return checksums
            try:
                # SHA256SUMS last: it is what updaters and the installer read first.
                for path in stale:
                    command('upload', tag, str(path), '--clobber')
            except subprocess.CalledProcessError as error:
                # A concurrent publisher replaced the same list; read again.
                print(f'Checksum upload exited {error.returncode}; retry {attempt} of {attempts}', flush=True)
                sleep(random.uniform(2, 6) * attempt)
            else:
                sleep(2)
    raise RuntimeError('Release checksum lists did not settle; rerun this job')


def publish(tag, output, command=gh, targets=None, cli=False, sleep=time.sleep):
    """Upload the downloads in `output` for `targets` (default: every platform
    present there), each of which must be complete, then rebuild the lists."""
    version = release_version(tag)
    output = output.resolve()
    local = {path.name: path for path in output.iterdir()
             if path.is_file() and (path.name.startswith('zuse-') or path.name == 'install.sh')}
    present = sorted({asset_target(version, name) for name in local if name != 'install.sh'})
    if targets is None:
        targets = present
    if not targets:
        raise ValueError('No downloads to publish')
    if set(present) - set(targets):
        raise ValueError('Downloads for other platforms: ' + ', '.join(sorted(set(present) - set(targets))))
    require_complete(tag, local, targets, cli)
    assets = release_assets(tag, command)
    # Retries retain previously published bytes, including signatures and
    # compression timestamps from an earlier attempt.
    for name, path in sorted(local.items()):
        if name == 'install.sh':
            continue
        if name in assets:
            print('Keeping published asset:', name)
            continue
        command('upload', tag, str(path))
    # Every platform carries the same installer; another may be replacing it now.
    installer = hashlib.sha256(local['install.sh'].read_bytes()).hexdigest()
    for attempt in range(1, 6):
        if asset_digest(assets.get('install.sh')) == installer:
            break
        try:
            command('upload', tag, str(local['install.sh']), '--clobber')
            break
        except subprocess.CalledProcessError:
            if attempt == 5:
                raise
            sleep(random.uniform(2, 6) * attempt)
            assets = release_assets(tag, command)
    return sync_checksums(tag, command, sleep=sleep)


def make_public(tag, prerelease, command=gh):
    """The first platform to finish publishes the draft. Later platforms leave
    the stable/pre-release choice alone, so rerunning an old release's missing
    platform never moves the latest release back to it."""
    if not json.loads(command('view', tag, '--json', 'isDraft'))['isDraft']:
        return False
    command('edit', tag, '--draft=false', '--prerelease' if prerelease else '--latest')
    return True


def summary(tag, command=gh):
    names = set(release_assets(tag, command))
    ready = complete_platforms(tag, names)
    lines = [f'### {tag} downloads', '', '| Platform | Published |', '| --- | --- |']
    lines += [f'| {target} | {"yes" if target in ready else "not yet"} |' for target in PLATFORMS]
    return '\n'.join(lines) + '\n'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('tag')
    parser.add_argument('output', type=Path)
    parser.add_argument('--platform', action='append', choices=sorted(PLATFORMS), dest='targets',
                        help='Platform to publish, such as linux-x86_64; defaults to every platform in OUTPUT')
    parser.add_argument('--cli', action='store_true', help='Also require each platform\'s standalone CLI archive')
    parser.add_argument('--check-only', action='store_true', help='Verify OUTPUT holds the platforms\' formats and publish nothing')
    parser.add_argument('--make-public', choices=('prerelease', 'stable'),
                        help='Publish the release if it is still a draft, after the checksums settle')
    parser.add_argument('--summary', type=Path, help='Append which platforms the release holds to this Markdown file')
    args = parser.parse_args()
    if args.check_only:
        require_complete(args.tag, [path.name for path in args.output.iterdir()], args.targets, args.cli)
    else:
        publish(args.tag, args.output, targets=args.targets, cli=args.cli)
        if args.make_public and make_public(args.tag, args.make_public == 'prerelease'):
            print(f'Published {args.tag}')
        if args.summary:
            with args.summary.open('a') as stream:
                stream.write(summary(args.tag))
