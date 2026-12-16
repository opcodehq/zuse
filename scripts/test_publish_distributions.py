"""Platforms publish into one release independently; checksum lists always
name exactly the downloads the release holds."""
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import types
import unittest
import urllib.error

import publish_distributions as publishing

VERSION = '0.30.0-preview.1'
TAG = 'v' + VERSION


def files_for(target, label='new'):
    names = publishing.platform_assets(VERSION, target, cli=True)
    return {name: f'{label} {name}'.encode() for name in names}


class FakeRelease:
    """The parts of `gh release` the publisher uses, with GitHub's behaviour:
    a name can only be replaced with --clobber, and assets carry digests."""

    def __init__(self, assets=None, draft=True, digests=True):
        self.assets = dict(assets or {})
        self.draft = draft
        self.digests = digests
        self.uploads = []
        self.edits = []
        self.before_upload = None
        self.fail_clobber = 0
        # GitHub gives every upload, including a replacement, a new asset id.
        self.ids = {name: index for index, name in enumerate(self.assets)}
        self.next_id = len(self.assets)

    def sums(self, name):
        return {line.split()[1]: line.split()[0] for line in self.assets[name].decode().splitlines()}

    def __call__(self, action, tag, *args):
        assert tag == TAG
        if action == 'view':
            field = args[args.index('--json') + 1]
            if field == 'isDraft':
                return json.dumps({'isDraft': self.draft})
            assets = []
            for name, data in self.assets.items():
                asset = {'name': name, 'state': 'uploaded', 'id': self.ids.get(name)}
                if self.digests:
                    asset['digest'] = 'sha256:' + hashlib.sha256(data).hexdigest()
                assets.append(asset)
            return json.dumps({'assets': assets})
        if action == 'upload':
            path = Path(args[0])
            if self.before_upload:
                hook, self.before_upload = self.before_upload, None
                hook(path.name)
            if path.name in self.assets:
                if '--clobber' not in args:
                    raise subprocess.CalledProcessError(1, 'gh release upload')
                if self.fail_clobber:
                    self.fail_clobber -= 1
                    raise subprocess.CalledProcessError(1, 'gh release upload')
            self.assets[path.name] = path.read_bytes()
            self.ids[path.name] = self.next_id = self.next_id + 1
            self.uploads.append(path.name)
            return ''
        if action == 'download':
            name = args[args.index('--pattern') + 1]
            (Path(args[args.index('--dir') + 1]) / name).write_bytes(self.assets[name])
            return ''
        if action == 'edit':
            self.edits.append(args)
            if '--draft=false' in args:
                self.draft = False
            return ''
        raise AssertionError(f'Unexpected release operation {action}')


class PublishTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.count = 0

    def output(self, files, installer=b'installer'):
        self.count += 1
        output = self.root / f'output-{self.count}'
        output.mkdir()
        for name, data in files.items():
            (output / name).write_bytes(data)
        (output / 'install.sh').write_bytes(installer)
        return output

    def publish(self, release, target, files=None, **options):
        output = self.output(files if files is not None else files_for(target))
        return publishing.publish(TAG, output, release, targets=[target], cli=True,
                                  sleep=lambda seconds: None, **options)

    def assert_lists_match_release(self, release):
        listed = release.sums('SHA256SUMS')
        if 'SHA256SUMS.cli' in release.assets:
            listed |= release.sums('SHA256SUMS.cli')
            self.assertTrue(all(name.startswith('zuse-cli-') for name in release.sums('SHA256SUMS.cli')))
        self.assertFalse([name for name in release.sums('SHA256SUMS') if name.startswith('zuse-cli-')])
        downloads = {name: data for name, data in release.assets.items() if name not in publishing.CHECKSUM_FILES}
        self.assertEqual(set(listed), set(downloads))
        for name, digest in listed.items():
            self.assertEqual(digest, hashlib.sha256(downloads[name]).hexdigest())

    def test_first_platform_publishes_the_draft_with_only_its_downloads_listed(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64')
        self.assertTrue(release.draft)
        self.assertEqual(release.uploads[-1], 'SHA256SUMS')
        self.assert_lists_match_release(release)
        self.assertEqual(publishing.complete_platforms(TAG, release.assets), ['linux-x86_64'])
        self.assertTrue(publishing.make_public(TAG, prerelease=True, command=release))
        self.assertEqual(release.edits, [('--draft=false', '--prerelease')])
        self.assertIn('| macos-aarch64 | not yet |', publishing.summary(TAG, release))

    def test_later_platforms_join_without_changing_the_release_track(self):
        release = FakeRelease()
        self.publish(release, 'macos-aarch64')
        publishing.make_public(TAG, prerelease=False, command=release)
        self.assertEqual(release.edits, [('--draft=false', '--latest')])
        archive = release.assets['zuse-%s-macos-aarch64.tar.gz' % VERSION]
        self.publish(release, 'windows-x86_64')
        self.assertFalse(publishing.make_public(TAG, prerelease=False, command=release))
        self.assertEqual(len(release.edits), 1)
        self.assertEqual(release.assets['zuse-%s-macos-aarch64.tar.gz' % VERSION], archive)
        self.assertEqual(publishing.complete_platforms(TAG, release.assets), ['macos-aarch64', 'windows-x86_64'])
        self.assert_lists_match_release(release)
        # The shared installer was identical, so it was uploaded once.
        self.assertEqual(release.uploads.count('install.sh'), 1)

    def test_platforms_finishing_together_converge_on_complete_lists(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64')

        def other_platform_publishes_meanwhile(name):
            # Linux arm64 read the asset list before macOS uploaded, and
            # writes its stale lists only after macOS finished.
            self.assertIn(name, publishing.CHECKSUM_FILES)
            self.publish(release, 'macos-x86_64')
            self.assert_lists_match_release(release)

        original = publishing.sync_checksums

        def sync(tag, command, **options):
            # Let arm64 upload its files, then interleave at its first list write.
            publishing.sync_checksums = original
            release.before_upload = other_platform_publishes_meanwhile
            return original(tag, command, **options)

        publishing.sync_checksums = sync
        try:
            self.publish(release, 'linux-aarch64')
        finally:
            publishing.sync_checksums = original
        self.assertEqual(publishing.complete_platforms(TAG, release.assets),
                         ['linux-x86_64', 'linux-aarch64', 'macos-x86_64'])
        self.assert_lists_match_release(release)

    def test_a_list_replaced_by_another_publisher_is_retried(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64')
        release.fail_clobber = 2
        self.publish(release, 'windows-x86_64')
        self.assert_lists_match_release(release)

    def test_reruns_keep_published_bytes_and_recover_an_interrupted_upload(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64', files=files_for('linux-x86_64', 'original'))
        # A previous attempt uploaded one file, then stopped before the lists.
        deb = f'zuse-{VERSION}-macos-x86_64.dmg'
        release.assets[deb] = b'previously uploaded'
        self.publish(release, 'linux-x86_64', files=files_for('linux-x86_64', 'rebuilt'))
        self.publish(release, 'macos-x86_64', files=files_for('macos-x86_64', 'rebuilt'))
        self.assertEqual(release.assets[deb], b'previously uploaded')
        self.assertTrue(all(data.startswith(b'original') for name, data in release.assets.items()
                            if 'linux-x86_64' in name))
        self.assert_lists_match_release(release)

    def test_assets_without_a_digest_are_hashed_from_their_bytes(self):
        release = FakeRelease(digests=False)
        release.assets['SHA256SUMS'] = b'stale\n'
        self.publish(release, 'linux-x86_64')
        self.assert_lists_match_release(release)
        uploads = len(release.uploads)
        publishing.sync_checksums(TAG, release, sleep=lambda seconds: None)
        self.assertEqual(len(release.uploads), uploads)

    def test_incomplete_or_foreign_downloads_publish_nothing(self):
        release = FakeRelease()
        files = files_for('macos-aarch64')
        files.pop(f'zuse-{VERSION}-macos-aarch64.dmg')
        with self.assertRaisesRegex(ValueError, r'missing: zuse-.*macos-aarch64\.dmg'):
            self.publish(release, 'macos-aarch64', files=files)
        files = files_for('macos-aarch64') | files_for('linux-x86_64')
        with self.assertRaisesRegex(ValueError, 'other platforms: linux-x86_64'):
            self.publish(release, 'macos-aarch64', files=files)
        files = {f'zuse-0.29.0-macos-aarch64.dmg': b'old'} | files_for('macos-aarch64')
        with self.assertRaisesRegex(ValueError, 'Unexpected release asset'):
            self.publish(release, 'macos-aarch64', files=files)
        self.assertEqual(release.assets, {})

    def test_a_failed_upload_leaves_the_lists_untouched(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64')
        before = dict(release.assets)

        def fail(name):
            raise subprocess.CalledProcessError(1, 'gh release upload')

        release.before_upload = fail
        with self.assertRaises(subprocess.CalledProcessError):
            self.publish(release, 'windows-x86_64')
        self.assertEqual(release.assets, before)

    def test_unfinished_assets_are_not_listed(self):
        release = FakeRelease()
        self.publish(release, 'linux-x86_64')
        view = release.__call__

        def command(action, tag, *args):
            result = view(action, tag, *args)
            if action == 'view' and 'assets' in args:
                data = json.loads(result)
                data['assets'].append({'name': f'zuse-{VERSION}-windows-x86_64.zip', 'state': 'starter'})
                return json.dumps(data)
            return result

        publishing.sync_checksums(TAG, command, sleep=lambda seconds: None)
        self.assertNotIn(f'zuse-{VERSION}-windows-x86_64.zip', release.sums('SHA256SUMS'))

    def test_full_release_check_still_requires_every_platform(self):
        names = {'install.sh'}
        for target in publishing.PLATFORMS:
            names |= publishing.platform_assets(VERSION, target, cli=True)
        publishing.require_complete(TAG, names, cli=True)
        with self.assertRaisesRegex(ValueError, 'windows-x86_64-setup.exe'):
            publishing.require_complete(TAG, names - {f'zuse-{VERSION}-windows-x86_64-setup.exe'})


def installer():
    source = Path(__file__).with_name('install.sh').read_text().split("<<'PY'\n", 1)[1].rsplit('\nPY\n', 1)[0]
    module = types.ModuleType('installer_bootstrap')
    exec(compile(source, 'install.sh', 'exec'), module.__dict__)
    return module


def github_release(tag, assets, prerelease=False, draft=False):
    version = tag[1:]
    return {'tag_name': tag, 'prerelease': prerelease, 'draft': draft,
            'assets': [{'name': name.replace('{v}', version)} for name in assets]}


class InstallerSelectionTests(unittest.TestCase):
    linux = ['SHA256SUMS', 'zuse-{v}-linux-x86_64.tar.gz', 'SHA256SUMS.cli', 'zuse-cli-{v}-linux-x86_64.tar.gz']
    macos = ['SHA256SUMS', 'zuse-{v}-macos-aarch64.tar.gz']

    def select(self, latest, releases, system='linux', arch='x86_64', cli=False):
        def download(url):
            if url.endswith('/latest'):
                if latest is None:
                    raise urllib.error.HTTPError(url, 404, 'Not Found', {}, io.BytesIO())
                return json.dumps(latest).encode()
            return json.dumps(releases).encode()
        return installer().newest_with_download(download, system, arch, cli)

    def test_latest_stable_with_this_platform_is_used(self):
        latest = github_release('v0.30.0', self.linux)
        self.assertEqual(self.select(latest, []), 'v0.30.0')

    def test_a_stable_release_still_gaining_platforms_falls_back_to_the_previous_stable(self):
        latest = github_release('v0.30.0', self.macos)
        releases = [github_release('v0.31.0-preview.1', self.linux, prerelease=True), latest,
                    github_release('v0.29.0', self.linux)]
        self.assertEqual(self.select(latest, releases), 'v0.29.0')
        self.assertEqual(self.select(latest, releases, 'macos', 'aarch64'), 'v0.30.0')

    def test_without_stable_releases_the_newest_preview_with_this_platform_is_used(self):
        releases = [github_release('v0.30.0-preview.2', self.macos, prerelease=True),
                    github_release('v0.30.0-preview.3', self.linux, prerelease=True, draft=True),
                    github_release('v0.30.0-preview.1', self.linux, prerelease=True)]
        self.assertEqual(self.select(None, releases), 'v0.30.0-preview.1')
        self.assertEqual(self.select(None, releases, cli=True), 'v0.30.0-preview.1')
        with self.assertRaisesRegex(ValueError, 'download for this computer'):
            self.select(None, releases, 'linux', 'aarch64')


if __name__ == '__main__':
    unittest.main()
