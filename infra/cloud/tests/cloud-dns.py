"""Cloud computer resolver fallback: rendering, idempotency, writes, certification."""
import importlib.util
import os
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / 'cloud-dns.py'
spec = importlib.util.spec_from_file_location('cloud_dns', SCRIPT)
dns = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dns)

PROVIDER = 'nameserver 10.122.0.1\n'


class Render(unittest.TestCase):
    def test_provider_stays_first_with_public_fallbacks(self):
        text, reason = dns.render(PROVIDER)
        self.assertIsNone(reason)
        self.assertEqual(dns.nameservers_of(text), ['10.122.0.1', '1.1.1.1', '8.8.8.8'])
        self.assertTrue(text.startswith(dns.MARKER))
        self.assertIn('options timeout:1 attempts:3\n', text)

    def test_idempotent(self):
        for source in (PROVIDER, 'nameserver 10.0.0.2\nnameserver 10.0.0.3\nsearch a.internal\n',
                       'nameserver 8.8.8.8\n', 'nameserver 10.1.1.1\noptions rotate ndots:2 timeout:5\n'):
            with self.subTest(source=source):
                once, _ = dns.render(source)
                twice, reason = dns.render(once)
                self.assertIsNone(reason)
                self.assertEqual(once, twice)

    def test_never_more_than_three_and_keeps_two_provider_servers(self):
        text, _ = dns.render('nameserver 10.0.0.2\nnameserver 10.0.0.3\nnameserver 10.0.0.4\n')
        self.assertEqual(dns.nameservers_of(text), ['10.0.0.2', '10.0.0.3', '1.1.1.1'])

    def test_keeps_search_and_options_but_drops_rotate_and_timeouts(self):
        text, _ = dns.render('# provider\ndomain example.internal\nsearch a b\n'
                             'nameserver 10.0.0.2\noptions rotate ndots:2 timeout:5 attempts:1\n')
        self.assertIn('domain example.internal\nsearch a b\n', text)
        self.assertIn('options ndots:2 timeout:1 attempts:3\n', text)
        self.assertNotIn('rotate', text)
        self.assertNotIn('# provider', text)

    def test_provider_rewrite_is_repaired_again(self):
        managed, _ = dns.render(PROVIDER)
        # A snapshot restore or boot puts the provider file back.
        again, _ = dns.render(PROVIDER)
        self.assertEqual(managed, again)
        moved, _ = dns.render('nameserver 10.122.0.9\n')
        self.assertEqual(dns.nameservers_of(moved)[0], '10.122.0.9')

    def test_local_resolvers_and_empty_files_are_left_alone(self):
        for source, reason in (('nameserver 127.0.0.53\noptions edns0\n', 'local_resolver'),
                               ('nameserver 127.0.0.11\n', 'local_resolver'),
                               ('nameserver 10.0.0.2\nnameserver ::1\n', 'local_resolver'),
                               ('# nothing\n', 'no_nameserver'), ('', 'no_nameserver')):
            with self.subTest(source=source):
                self.assertEqual(dns.render(source), (None, reason))


class Apply(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.directory.name, 'resolv.conf')

    def tearDown(self):
        self.directory.cleanup()

    def test_applies_once_then_unchanged(self):
        Path(self.path).write_text(PROVIDER)
        first = dns.apply(self.path)
        self.assertEqual(first['status'], 'applied')
        self.assertEqual(first['write'], 'replaced')
        self.assertEqual(first['nameservers'], ['10.122.0.1', '1.1.1.1', '8.8.8.8'])
        self.assertEqual(os.stat(self.path).st_mode & 0o777, 0o644)
        before = os.stat(self.path).st_ino
        self.assertEqual(dns.apply(self.path)['status'], 'unchanged')
        self.assertEqual(os.stat(self.path).st_ino, before)
        self.assertEqual(sorted(os.listdir(self.directory.name)), ['resolv.conf'])

    def test_skips_local_resolver_and_missing_file(self):
        self.assertEqual(dns.apply(self.path), {'version': 1, 'status': 'skipped', 'reason': 'missing'})
        Path(self.path).write_text('nameserver 127.0.0.53\n')
        self.assertEqual(dns.apply(self.path)['reason'], 'local_resolver')
        self.assertEqual(Path(self.path).read_text(), 'nameserver 127.0.0.53\n')

    def test_link_to_generated_provider_file_becomes_regular_file(self):
        target = os.path.join(self.directory.name, 'generated.conf')
        Path(target).write_text(PROVIDER)
        os.symlink(target, self.path)
        result = dns.apply(self.path)
        self.assertEqual(result['status'], 'applied')
        self.assertTrue(result['replacedLink'])
        self.assertFalse(os.path.islink(self.path))
        self.assertEqual(Path(target).read_text(), PROVIDER)
        self.assertEqual(dns.apply(self.path)['status'], 'unchanged')

    def test_dangling_link_is_skipped(self):
        os.symlink(os.path.join(self.directory.name, 'absent'), self.path)
        self.assertEqual(dns.apply(self.path)['reason'], 'dangling_link')

    def test_bind_mounted_file_is_written_in_place(self):
        Path(self.path).write_text(PROVIDER)
        original = dns.os.replace

        def busy(source, destination):
            raise OSError(16, 'Device or resource busy')
        dns.os.replace = busy
        try:
            result = dns.apply(self.path)
        finally:
            dns.os.replace = original
        self.assertEqual(result['write'], 'in-place')
        self.assertEqual(dns.nameservers_of(Path(self.path).read_text())[1:], ['1.1.1.1', '8.8.8.8'])
        self.assertEqual(sorted(os.listdir(self.directory.name)), ['resolv.conf'])

    def test_cli_prints_one_json_line(self):
        Path(self.path).write_text(PROVIDER)
        self.assertEqual(dns.main(['apply', '--path', self.path]), 0)


class Certify(unittest.TestCase):
    def test_all_lookups_must_succeed(self):
        result = dns.certify('github.com', 50, 30, resolve=lambda name: [('addr',)])
        self.assertEqual((result['status'], result['failures'], result['count']), ('certified', 0, 50))

    def test_one_failure_fails_certification(self):
        calls = []

        def flaky(name):
            calls.append(name)
            if len(calls) == 7:
                raise OSError(-3, 'Temporary failure in name resolution')
            return [('addr',)]
        result = dns.certify('github.com', 50, 30, resolve=flaky)
        self.assertEqual((result['status'], result['failures']), ('failed', 1))
        self.assertEqual(result['errors'], {'OSError:-3': 1})
        self.assertEqual(len(calls), 50)

    def test_slow_lookups_fail_the_budget(self):
        ticks = iter([0.0, 31.0])
        result = dns.certify('github.com', 3, 30, resolve=lambda name: [1], clock=lambda: next(ticks))
        self.assertEqual((result['status'], result['failures']), ('failed', 0))

    def test_cli_rejects_unbounded_counts(self):
        self.assertEqual(dns.main(['certify', '--count', '0']), 2)


class ManagedBase(unittest.TestCase):
    source = (SCRIPT.parent / 'managed-base-install.sh').read_text()

    def test_fallback_precedes_every_download(self):
        early = self.source.index('"$dns_runtime" cloud-dns apply')
        self.assertLess(early, self.source.index('apt-get update'))
        self.assertLess(early, self.source.index('curl -fsSL'))

    def test_base_is_certified_before_capture(self):
        apply = self.source.index('/usr/local/bin/zuse-cloud-runtime cloud-dns apply')
        certify = self.source.index('/usr/local/bin/zuse-cloud-runtime cloud-dns certify --host github.com --count 50')
        self.assertLess(self.source.index('install -m 755 "$bundle_root/runtime" /usr/local/bin/zuse-cloud-runtime'), apply)
        self.assertLess(apply, certify)
        self.assertLess(certify, self.source.index('prepare-image --plan'))
        self.assertIn('base_dns_certification_failed', self.source)


if __name__ == '__main__':
    unittest.main()
