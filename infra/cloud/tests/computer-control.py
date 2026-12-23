#!/usr/bin/env python3
"""The supervisor's parser against the examples the Rust side reads."""
import importlib.util
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[3]
FIXTURES = ROOT / 'crates/protocol/fixtures/computer-control/v1'
spec = importlib.util.spec_from_file_location('computer_control', ROOT / 'infra/cloud/runtime-supervisor.py')
control = importlib.util.module_from_spec(spec)
spec.loader.exec_module(control)


class ComputerControlTest(unittest.TestCase):
    def commands(self):
        found = {path.stem: json.loads(path.read_text()) for path in sorted(FIXTURES.glob('*.json'))}
        return {name: fixture for name, fixture in found.items() if fixture['kind'] == 'command'}

    def test_every_shared_command_reads_the_same_here_as_on_the_server(self):
        commands = self.commands()
        self.assertGreaterEqual(len(commands), 20)
        for name, fixture in commands.items():
            with self.subTest(name):
                if 'refusal' in fixture:
                    with self.assertRaises(control.Rejected) as refused:
                        control.parse_command(fixture['frame'])
                    self.assertEqual(str(refused.exception), fixture['refusal'])
                else:
                    self.assertEqual(control.parse_command(fixture['frame']), fixture['frame'])

    def test_every_action_and_every_refusal_has_an_example(self):
        commands = self.commands()
        self.assertEqual({f['frame']['command']['action'] for f in commands.values() if 'refusal' not in f},
                         {'start', 'stop', 'swap', 'restore'})
        self.assertEqual({f['refusal'].removeprefix('computer_control_') for f in commands.values() if 'refusal' in f},
                         {'frame_invalid', 'version_unsupported', 'fence_invalid', 'step_id_invalid', 'command_invalid', 'order_invalid'})


if __name__ == '__main__':
    unittest.main()
