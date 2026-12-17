"""The desktop release gate must fail a release it could not test.

0.28.0-preview.11 shipped with the gate green after it logged "No staging
access ... No flow was tested": a missing secret looked like a staging outage,
and outages exited 0. See internal-docs/reliability/verification-gaps.md (VER-2).
"""
import os
import pathlib
import subprocess
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
GATE = ROOT / 'scripts' / 'desktop-release-gate.sh'
WORKFLOW = ROOT / '.github' / 'workflows' / 'desktop-release-gate.yml'
RELEASE = ROOT / '.github' / 'workflows' / 'release.yml'


def run_gate(**env):
    clean = {k: v for k, v in os.environ.items() if not k.startswith('ZUSE_GATE_')}
    clean.pop('GITHUB_STEP_SUMMARY', None)
    clean.update(env)
    return subprocess.run(['bash', str(GATE)], env=clean, capture_output=True, text=True, timeout=60)


class GateWithoutStagingAccess(unittest.TestCase):
    def test_a_release_without_staging_access_fails_and_names_the_secret(self):
        result = run_gate(ZUSE_GATE_FOR_RELEASE='1')
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn('DESKTOP_GATE_SSH_KEY', result.stdout)
        self.assertIn('blocks the release', result.stdout)

    def test_a_manual_run_without_staging_access_reports_but_does_not_block(self):
        result = run_gate()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('DESKTOP_GATE_SSH_KEY', result.stdout)
        self.assertIn('not blocking', result.stdout)


class ReleaseRunsTheGateAsBlocking(unittest.TestCase):
    def test_called_workflow_defaults_to_release_mode(self):
        text = WORKFLOW.read_text()
        call = text.split('workflow_call:', 1)[1].split('permissions:', 1)[0]
        self.assertRegex(call, r'release:\s*\n\s*type: boolean\s*\n\s*default: true')
        self.assertIn("ZUSE_GATE_FOR_RELEASE: ${{ (inputs.release || startsWith(github.ref, 'refs/tags/v')) && '1' || '0' }}", text)

    def test_release_does_not_opt_out(self):
        text = RELEASE.read_text()
        gate = text.split('desktop-gate:', 1)[1].split('\n  web:', 1)[0]
        self.assertIn('uses: ./.github/workflows/desktop-release-gate.yml', gate)
        self.assertNotRegex(gate, r'release:\s*false')


if __name__ == '__main__':
    unittest.main()
