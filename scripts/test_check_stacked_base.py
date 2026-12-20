"""A stacked PR must not merge into, or silently land on, a branch whose PR already merged."""
import unittest

from check_stacked_base import base_verdict, landed_verdict


def pr(number, state, merged_at=None):
    return {'number': number, 'state': state, 'mergedAt': merged_at}


# #1017 merged into main at 18:56; #1024 merged into #1017's branch at 20:27.
PARENT_MERGED = [pr(1017, 'MERGED', '2026-12-16T18:56:17Z')]
CHILD_MERGED_AT = '2026-12-16T20:27:04Z'


class StackedBaseTests(unittest.TestCase):
    def test_refuses_a_base_whose_pr_already_merged(self):
        ok, why = base_verdict('swarajbachu/cloud-intern-repo-and-access', PARENT_MERGED)
        self.assertFalse(ok)
        self.assertIn('#1017', why)

    def test_refuses_a_base_whose_pr_was_closed_unmerged(self):
        ok, _ = base_verdict('feature', [pr(7, 'CLOSED')])
        self.assertFalse(ok)

    def test_allows_main_and_a_base_that_is_still_open(self):
        self.assertTrue(base_verdict('main', PARENT_MERGED)[0])
        # A reopened replacement PR for the same branch keeps it live.
        self.assertTrue(base_verdict('feature', [pr(1, 'MERGED', 'x'), pr(2, 'OPEN')])[0])

    def test_reports_a_merge_that_landed_on_a_dead_base(self):
        ok, why = landed_verdict('swarajbachu/cloud-intern-repo-and-access', PARENT_MERGED,
                                 on_default=False, merged_at=CHILD_MERGED_AT)
        self.assertFalse(ok)
        self.assertIn('did NOT reach main', why)

    def test_a_merge_folded_into_a_parent_that_merged_later_is_fine(self):
        # #684 merged into its base 8 s before the base PR #683 squash-merged into main.
        later = [pr(683, 'MERGED', '2026-12-08T10:19:16Z')]
        self.assertTrue(landed_verdict('one-runtime-adapter', later, False, '2026-12-08T10:19:08Z')[0])

    def test_a_merge_commit_already_on_main_is_fine(self):
        # #759: a stack merged without squashing; its commit reached main directly.
        self.assertTrue(landed_verdict('feature', PARENT_MERGED, True, CHILD_MERGED_AT)[0])


if __name__ == '__main__':
    unittest.main()
