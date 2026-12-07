"""Release reuse must be complete, immutable, and avoid duplicate compilation."""
import unittest
from unittest.mock import Mock

from release_prebuild import EXPECTED, find_prebuild


def run(run_id=42, status='completed', conclusion='success', commit='abc', branch='main', event='push'):
    return dict(id=run_id, status=status, conclusion=conclusion, head_sha=commit,
                head_branch=branch, event=event)


def artifacts(missing=(), expired=()):
    return {'artifacts': [{'name': name, 'expired': name in expired}
                          for name in EXPECTED if name not in missing]}


class PrebuildTests(unittest.TestCase):
    def lookup(self, responses, **kwargs):
        request = Mock(side_effect=responses)
        result = find_prebuild('owner/repo', 'abc', request=request, **kwargs)
        return result, request

    def test_rejects_wrong_commit_branch_or_event(self):
        for other in [run(commit='def'), run(branch='other'), run(event='pull_request')]:
            result, request = self.lookup([{'workflow_runs': [other]}])
            self.assertEqual(result, '')
            self.assertEqual(request.call_count, 1)

    def test_commit_mismatch_while_waiting_fails_closed(self):
        with self.assertRaisesRegex(ValueError, 'commit changed'):
            self.lookup([{'workflow_runs': [run(status='queued', conclusion=None)]}, run(commit='def')])


if __name__ == '__main__':
    unittest.main()
