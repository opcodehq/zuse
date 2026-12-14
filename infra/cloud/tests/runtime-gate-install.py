"""The worker must execute the installed gate before recording compatibility."""
import contextlib
import io
from pathlib import Path
import os
import runpy
import tempfile
import unittest
from unittest.mock import patch

installer = runpy.run_path(str(Path(__file__).parents[1] / 'runtime-gate-install.py'))


class GateInstallation(unittest.TestCase):
    def test_review_installer_maps_system_exit_and_exceptions_to_unsupported(self):
        for error in (SystemExit(2), RuntimeError('unsupported layout'), ValueError('unsafe')):
            def fail(*args, **kwargs):
                raise error

            with self.subTest(error=type(error).__name__), contextlib.redirect_stderr(io.StringIO()):
                with patch.dict(installer['main'].__globals__,
                                GATE_SOURCE='gate', HELPER_SOURCE='helper', install=fail):
                    self.assertEqual(installer['main'](), 3)

    def test_source_marker_alone_never_produces_receipt(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {
                'usr/local/lib/zuse/harness-release.py':
                    'def environment(args):\n    if True:\n' + installer['LEGACY'] + '\n            return False\n    return args.command\n',
                'usr/local/lib/zuse/launch-rust-runtime-core': '/usr/local/lib/zuse/harness-release.py',
                'usr/local/libexec/zuse/runtime-update.py': 'def store_release(): pass',
                'usr/local/bin/zuse-cloud-runtime': 'installed binary',
                'usr/local/share/zuse/runtime-release-signing.pub': 'key',
            }
            for path, contents in files.items():
                target = root / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(contents)
            (root / 'opt/zuse/runtime/releases').mkdir(parents=True)
            executed = root / 'executed'
            source = f'def verified_runtime(args):\n    open({str(executed)!r}, "w").close()\n    return False'
            output = io.StringIO()
            with contextlib.redirect_stdout(output), self.assertRaises(ValueError):
                installer['install'](source, root, os.getuid())
            self.assertEqual((root / 'usr/local/lib/zuse/harness-release.py').read_text(), files['usr/local/lib/zuse/harness-release.py'], 'failed verification must preserve the old gate')
            self.assertEqual(output.getvalue(), '', 'failed verification must not issue a receipt')


if __name__ == '__main__':
    unittest.main()
