"""The desktop release gate must fail when it could not test.

0.28.0-preview.11 shipped with the gate green after it logged "No staging
access ... No flow was tested": a missing secret looked like a staging outage,
and outages exited 0. See internal-docs/reliability/verification-gaps.md (VER-2).
"""
import os
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
GATE = ROOT / 'scripts' / 'desktop-release-gate.sh'
RELEASE = ROOT / '.github' / 'workflows' / 'release.yml'


def run_gate(*flows, **env):
    clean = {k: v for k, v in os.environ.items() if not k.startswith('ZUSE_GATE_')}
    clean.pop('GITHUB_STEP_SUMMARY', None)
    clean.update(env)
    return subprocess.run(['bash', str(GATE), *flows], env=clean, capture_output=True, text=True, timeout=60)


class NothingTestedIsNoPass(unittest.TestCase):
    def test_a_run_without_staging_access_fails_and_names_the_secret(self):
        result = run_gate()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn('DESKTOP_GATE_SSH_KEY', result.stdout)
        self.assertIn('nothing tested', result.stdout)

    def test_a_run_whose_flows_met_a_broken_staging_fails(self):
        """2026-12-27: the staging API did not come back after flow 3 restarted
        it, 14 of 17 flows never ran, and the run was a green check."""
        with tempfile.TemporaryDirectory() as folder:
            for name, body in (('cargo', 'case "$*" in\n'
                                '  *flow_1_*) echo DESKTOP RELEASE GATE PASSED;;\n'
                                '  *flow_*) echo DESKTOP RELEASE GATE INFRA FAILURE; exit 1;;\n'
                                'esac'), ('curl', 'printf 200')):
                stand_in = pathlib.Path(folder, name)
                stand_in.write_text(f'#!/usr/bin/env bash\n{body}\n')
                stand_in.chmod(0o755)
            result = run_gate('1', '2', PATH=f"{folder}:{os.environ['PATH']}",
                              ZUSE_GATE_TOKEN_COMMAND='true', ZUSE_GATE_RESTART_API_COMMAND='true',
                              ZUSE_GATE_SLACK_COMMAND='true')
        self.assertIn('| passed (attempt 1) |', result.stdout, result.stderr)
        self.assertIn('**infra** after 2 attempts', result.stdout)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)

    def test_release_runs_the_gate(self):
        text = RELEASE.read_text()
        gate = text.split('desktop-gate:', 1)[1].split('\n  web:', 1)[0]
        self.assertIn('uses: ./.github/workflows/desktop-release-gate.yml', gate)


if __name__ == '__main__':
    unittest.main()
