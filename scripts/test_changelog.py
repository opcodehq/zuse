"""Unreleased entries live in changelog.d, so pull requests never edit the same lines."""
from pathlib import Path
import tempfile
import unittest

from changelog import edit_problem, main, parse, release
from release_notes import release_notes

OLD = '# Changelog\n\n## 0.30.2 - 2026-12-27\n\n### Fixed\n\n- Old fix.\n'


class ChangelogTests(unittest.TestCase):
    def test_rejects_a_file_the_release_could_not_place(self):
        for text in ('- No section.\n', '### New\n\n- Odd section.\n', '## Added\n\n- Level.\n',
                     '### Added\n\nNo bullet.\n', '### Added\n', ''):
            with self.subTest(text), self.assertRaises(ValueError):
                parse('x.md', text)

    def test_release_moves_files_into_a_new_version_and_keeps_held_ones(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            notes = root / 'changelog.d'
            notes.mkdir()
            (notes / 'README.md').write_text('How to\n')
            (notes / 'a.md').write_text('### Fixed\n\n- Fix A,\n  wrapped.\n\n### Added\n\n- New A.\n')
            (notes / 'b.md').write_text('### Added\n- New B.\n')
            (notes / 'later.md').write_text('### Added\n\n- Later.\n')
            (root / 'CHANGELOG.md').write_text(OLD)
            main(['release', '0.30.3', '--hold', 'later'], root)
            text = (root / 'CHANGELOG.md').read_text()
            self.assertEqual(sorted(p.name for p in notes.iterdir()), ['README.md', 'later.md'])
        # Read back by the script that writes the GitHub release.
        self.assertEqual(release_notes(text, 'v0.30.3'),
                         '### Added\n\n- New A.\n- New B.\n\n### Fixed\n\n- Fix A,\n  wrapped.\n')
        self.assertEqual(release_notes(text, 'v0.30.2'), '### Fixed\n\n- Old fix.\n')

    def test_release_never_drops_entries_left_under_unreleased(self):
        new = [{'Added': ['- New.']}]
        left = OLD.replace('## 0.30.2', '## Unreleased\n\n### Added\n\n- Left.\n\n## 0.30.2')
        with self.assertRaisesRegex(ValueError, 'Unreleased'):
            release(left, new, '0.30.3', '2026-12-28')
        empty = OLD.replace('## 0.30.2', '## Unreleased\n\n## 0.30.2')
        self.assertNotIn('Unreleased', release(empty, new, '0.30.3', '2026-12-28'))
        with self.assertRaisesRegex(ValueError, 'already has'):
            release(OLD, new, '0.30.2', '2026-12-28')

    def test_only_a_release_adds_entries_to_the_changelog(self):
        self.assertIn('changelog.d', edit_problem(OLD, OLD + '- Added by a pull request.\n'))
        self.assertIsNone(edit_problem(OLD, OLD))
        self.assertIsNone(edit_problem(OLD, OLD.replace('Old fix', 'Reworded fix')))
        self.assertIsNone(edit_problem(
            OLD, release(OLD, [{'Added': ['- New.']}], '0.30.3', '2026-12-28')))


if __name__ == '__main__':
    unittest.main()
