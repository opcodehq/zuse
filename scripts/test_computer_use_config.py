import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("computer-use-config.py")
spec = importlib.util.spec_from_file_location("computer_use_config", SCRIPT)
config = importlib.util.module_from_spec(spec)
spec.loader.exec_module(config)


class ComputerUseConfiguration(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.TemporaryDirectory()
        self.addCleanup(self.root.cleanup)
        self.executable = Path(self.root.name) / "cu with spaces"
        self.executable.write_text("#!/bin/sh\nprintf started > executable-started\nexit 99\n")
        self.executable.chmod(0o700)

    def test_default_is_untrusted_and_has_no_read_or_credential_exemptions(self):
        server = config.configuration(self.executable)["servers"]["opcode-cu"]
        self.assertFalse(server["trusted"])
        self.assertEqual(server["readOnlyTools"], [])
        self.assertEqual(server["connection"]["env_refs"], {})
        self.assertEqual(server["connection"]["args"], ["mcp", "--no-preview"])


if __name__ == "__main__":
    unittest.main()
