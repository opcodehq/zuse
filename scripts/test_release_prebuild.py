"""Release reuse must be complete, immutable, and avoid duplicate compilation."""
import unittest
from unittest.mock import Mock

from release_prebuild import EXPECTED, find_prebuild, wait_for_platform


def run(run_id=42, status='completed', conclusion='success', commit='abc', branch='main', event='push'):
    return dict(id=run_id, status=status, conclusion=conclusion, head_sha=commit,
                head_branch=branch, event=event)


def artifacts(missing=(), expired=()):
    return {'artifacts': [{'name': name, 'expired': name in expired}
                          for name in EXPECTED if name not in missing]}


def job(platform, arch, status='in_progress', conclusion=None):
    target = {'linux': 'unknown-linux-gnu', 'macos': 'apple-darwin',
              'windows': 'pc-windows-msvc'}[platform]
    return dict(name=f'binaries / build (runner, {platform}, {arch}, {arch}-{target}) / build',
                status=status, conclusion=conclusion)


def jobs(*items):
    return {'jobs': [dict(name='binaries / web / web', status='completed', conclusion='success'), *items]}


class PrebuildTests(unittest.TestCase):
    def lookup(self, responses):
        request = Mock(side_effect=responses)
        return find_prebuild('owner/repo', 'abc', request=request), request

    def wait(self, responses, platform='linux', arch='x86_64', **kwargs):
        request = Mock(side_effect=responses)
        sleep = Mock()
        result = wait_for_platform('owner/repo', 'abc', '42', platform, arch,
                                   request=request, sleep=sleep, **kwargs)
        return result, sleep

    def test_rejects_wrong_commit_branch_or_event(self):
        for other in [run(commit='def'), run(branch='other'), run(event='pull_request')]:
            result, request = self.lookup([{'workflow_runs': [other]}])
            self.assertEqual(result, ('', False))
            self.assertEqual(request.call_count, 1)

    def test_complete_run_is_reused(self):
        result, _ = self.lookup([{'workflow_runs': [run()]}, artifacts()])
        self.assertEqual(result, ('42', True))

    def test_records_run_in_flight_without_waiting(self):
        result, request = self.lookup([{'workflow_runs': [run(7, conclusion='failure'),
                                                          run(9, status='queued', conclusion=None)]}])
        self.assertEqual(result, ('9', False))
        self.assertEqual(request.call_count, 1)

    def test_no_run_means_compiling(self):
        self.assertEqual(wait_for_platform('owner/repo', 'abc', '', 'linux', 'x86_64', request=Mock()), '')

    def test_present_artifact_is_used_while_other_platforms_build(self):
        result, sleep = self.wait([run(status='in_progress', conclusion=None),
                                   artifacts(missing={'unsigned-macos-aarch64', 'unsigned-windows-x86_64'})])
        self.assertEqual(result, '42')
        sleep.assert_not_called()

    def test_waits_only_for_its_own_platform(self):
        missing = {'unsigned-macos-aarch64'}
        other_failed = job('linux', 'x86_64', 'completed', 'failure')
        result, sleep = self.wait([
            run(status='in_progress', conclusion=None), artifacts(missing=missing),
            jobs(other_failed, job('macos', 'aarch64')),
            run(status='in_progress', conclusion=None), artifacts()], platform='macos', arch='aarch64')
        self.assertEqual(result, '42')
        self.assertEqual(sleep.call_count, 1)

    def test_windows_also_needs_the_wsl_engine(self):
        engine = dict(name='binaries / wsl-engine / build', status='completed', conclusion='failure')
        progress = run(status='in_progress', conclusion=None)
        responses = [progress, artifacts(missing={'wsl-engine-x86_64'}),
                     jobs(engine, job('windows', 'x86_64'))]
        self.assertEqual(self.wait(responses, platform='windows')[0], '')
        self.assertEqual(self.wait([progress, artifacts(missing={'wsl-engine-x86_64'})],
                                   platform='linux')[0], '42')

    def test_failed_or_cancelled_platform_falls_back(self):
        for conclusion in ['failure', 'cancelled']:
            result, sleep = self.wait([
                run(status='in_progress', conclusion=None), artifacts(missing={'unsigned-macos-aarch64'}),
                jobs(job('macos', 'aarch64', 'completed', conclusion))], platform='macos', arch='aarch64')
            self.assertEqual(result, '')
            sleep.assert_not_called()

    def test_finished_run_without_artifact_falls_back(self):
        result, _ = self.wait([run(conclusion='failure'), artifacts(missing={'unsigned-linux-x86_64'}),
                               jobs(job('linux', 'x86_64', 'completed', 'success'))])
        self.assertEqual(result, '')

    def test_expired_artifact_is_not_used(self):
        result, _ = self.wait([run(), artifacts(expired={'web-assets'}), jobs()])
        self.assertEqual(result, '')

    def test_commit_mismatch_while_waiting_fails_closed(self):
        with self.assertRaisesRegex(ValueError, 'commit changed'):
            self.wait([run(commit='def')])

    def test_times_out_instead_of_compiling_twice(self):
        pending = [run(status='in_progress', conclusion=None), artifacts(missing={'unsigned-linux-x86_64'}),
                   jobs(job('linux', 'x86_64'))]
        clock = Mock(side_effect=[0, 0, 10])
        with self.assertRaises(TimeoutError):
            self.wait(pending * 2, clock=clock, timeout=5)

    def test_queued_prebuild_bails_out_to_compile(self):
        queued = [run(status='queued', conclusion=None), artifacts(missing={'unsigned-macos-aarch64'}),
                  jobs(job('macos', 'aarch64', 'queued'))]
        clock = Mock(side_effect=[0, 0, 100])
        result, sleep = self.wait(queued * 2, platform='macos', arch='aarch64', clock=clock, queue_timeout=90)
        self.assertEqual(result, '')
        self.assertEqual(sleep.call_count, 1)


if __name__ == '__main__':
    unittest.main()
