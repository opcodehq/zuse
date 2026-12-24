import importlib.util
from pathlib import Path
import tempfile
import unittest

SCRIPT = Path(__file__).parent / "acceptance/team-live/computer.py"
SPEC = importlib.util.spec_from_file_location("team_live_computer", SCRIPT)
computer = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(computer)


class FastFlowsCleanupTest(unittest.TestCase):
    def test_a_run_removes_its_own_computers_data_and_no_other(self):
        with tempfile.TemporaryDirectory() as temporary:
            temporary = Path(temporary)
            computer.SHORT = temporary / "short"
            computer.remove_data(temporary / "mine/computers")  # nothing was ever booted
            data = {}
            for run in ("mine", "mine-too", "other"):
                root = temporary / run / "computers/zr-1"
                root.mkdir(parents=True)
                computer.link_data(root)
                data[run] = computer.data_folder(root)
                data[run].mkdir()
                (data[run] / "state.sqlite").write_text(run)
            young = computer.SHORT / "still-without-its-link"
            young.mkdir()

            computer.remove_data(temporary / "mine/computers")

            self.assertFalse(data["mine"].parent.exists())
            self.assertEqual((data["mine-too"] / "state.sqlite").read_text(), "mine-too")
            self.assertEqual((data["other"] / "state.sqlite").read_text(), "other")
            self.assertTrue(young.is_dir())


if __name__ == "__main__":
    unittest.main()
