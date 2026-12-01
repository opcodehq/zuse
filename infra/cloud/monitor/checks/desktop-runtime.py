#!/usr/bin/env python3
"""Regressions for recovery floods, desktop events, and CLI bus inheritance."""
import ast
from collections import Counter, deque
from contextlib import redirect_stdout
import io
import os
from pathlib import Path
import runpy
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

ROOT = Path(__file__).resolve().parents[1]
MOTION = runpy.run_path(str(ROOT / "checks/mixed-motion.py"))


class RecoveryTests(unittest.TestCase):
    def validate(self, counts):
        with redirect_stdout(io.StringIO()):
            MOTION["validate_sample"](counts, 100_000, 1)

    def test_small_full_recoveries_cannot_pass_as_patches(self):
        kind = MOTION["packet_kind"](0xc0000100)
        with self.assertRaisesRegex(AssertionError, "Repeated recovery"):
            self.validate(Counter({kind: 60}))

    def test_video_and_raster_recoveries_share_the_limit(self):
        counts = Counter(MOTION["packet_kind"](flags) for flags in
                         [0x80000100] * 3 + [0xc0000100] * 3 + [0x100] * 54)
        with self.assertRaisesRegex(AssertionError, "Repeated recovery"):
            self.validate(counts)

    def test_ordinary_raster_patches_do_not_consume_the_recovery_budget(self):
        kind = MOTION["packet_kind"](0x40000100)
        self.validate(Counter({kind: 60}))


class DesktopEventsTests(unittest.TestCase):
    def test_a_focus_change_received_during_refresh_is_not_stranded(self):
        # Loading only the event callback avoids starting GTK or an X display.
        path = ROOT / "guest/zuse-apps"
        tree = ast.parse(path.read_text())
        callback = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == "desktop_events")
        events = deque([SimpleNamespace(type=28, atom=2)])
        refreshes = []

        def refresh():
            refreshes.append(True)
            if len(refreshes) == 1:
                events.append(SimpleNamespace(type=28, atom=2))

        scope = {
            "x11": SimpleNamespace(pending_events=lambda: len(events), next_event=events.popleft),
            "X": SimpleNamespace(PropertyNotify=28),
            "clients_atom": 1, "active_atom": 2, "update_windows": refresh,
        }
        exec(compile(ast.Module(body=[callback], type_ignores=[]), str(path), "exec"), scope)
        self.assertTrue(scope["desktop_events"](None, None))
        self.assertEqual(len(refreshes), 2)
        self.assertFalse(events)


class SessionBusTests(unittest.TestCase):
    def test_cli_apps_join_the_desktop_bus_even_with_no_or_another_caller_bus(self):
        for inherited in [None, "unix:path=/another-session"]:
            with self.subTest(inherited=inherited), tempfile.TemporaryDirectory() as work:
                state = Path(work)
                desktop_bus = "unix:path=/desktop-session"
                (state / "session-bus").write_text(desktop_bus + "\n")
                main = runpy.run_path(str(ROOT / "guest/zuse-monitor"))["main"]
                ready = Mock()
                main.__globals__.update(STATE=state, ensure_started=ready)
                command = ["example-app", "a file.txt"]
                with patch.dict(os.environ), patch.object(sys, "argv", ["zuse-monitor", "launch", *command]):
                    if inherited is None:
                        os.environ.pop("DBUS_SESSION_BUS_ADDRESS", None)
                    else:
                        os.environ["DBUS_SESSION_BUS_ADDRESS"] = inherited

                    def execute(executable, arguments):
                        ready.assert_called_once_with()
                        self.assertEqual(os.environ["DBUS_SESSION_BUS_ADDRESS"], desktop_bus)
                        self.assertEqual((executable, arguments), (command[0], command))

                    # execvp is the process boundary: check its environment
                    # without replacing this test runner with the application.
                    previous_umask = os.umask(0o077)
                    try:
                        with patch.object(os, "execvp", side_effect=execute) as launch:
                            main()
                        launch.assert_called_once()
                    finally:
                        os.umask(previous_umask)


if __name__ == "__main__":
    unittest.main()
