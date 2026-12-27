"""The Desktop archive carries exactly its own files, and a test video reaches the pull request."""
import contextlib
import importlib.machinery
import importlib.util
import io
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch

CLOUD = Path(__file__).parents[1]
bundle = runpy.run_path(str(CLOUD / 'monitor-bundle.py'))
loader = importlib.machinery.SourceFileLoader('zuse_computer', str(CLOUD / 'monitor/guest/zuse-computer'))
computer = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
loader.exec_module(computer)

PULL = 'https://github.com/acme/shop/pull/7'


class Archive(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        for name in ('zuse-capture', 'zuse-display', 'cu-x11'):
            (self.root / name).write_bytes(b'\x7fELF' + name.encode())
        (self.root / 'computer.mjs').write_text('// service')

    def test_built_files_install_at_their_paths(self):
        path = self.root / 'monitor.tar'
        bundle['archive'](self.root, path)
        bundle['install'](path, self.root / 'base')
        self.assertEqual((self.root / 'base/usr/local/lib/poof/computer.mjs').read_text(), '// service')
        self.assertEqual((self.root / 'base/usr/local/bin/zuse-computer').stat().st_mode & 0o777, 0o755)

    def test_a_script_cannot_stand_in_for_a_program(self):
        (self.root / 'cu-x11').write_text('#!/bin/sh')
        with self.assertRaisesRegex(ValueError, 'native_monitor_program_required'):
            bundle['archive'](self.root, self.root / 'monitor.tar')


class Post(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        film = Path(folder.name) / 'film.mp4'
        film.write_bytes(b'film')
        self.video = dict(title='Sign up', state='completed', summary=dict(passed=1, failed=0),
                          files=dict(video=str(film)),
                          chapters=[dict(status='passed', startSeconds=61, title='Greets @ada', note='<b>ok</b>')])

    def post(self, private=False, upload_error=None):
        """Post with GitHub, git and ffmpeg replaced. Returns the result and each comment tried."""
        comments = []

        def quiet(*command, **_):
            if command[:2] == ('gh', 'api'):
                return 'true' if private else 'false'
            if command[:3] == ('gh', 'pr', 'comment'):
                attached = '--attach' in command
                comments.append((attached, Path(command[command.index('--body-file') + 1]).read_text()))
                if attached and upload_error:
                    raise subprocess.CalledProcessError(1, command, stderr=upload_error)
            return 'https://github.com/acme/shop/pull/7#issuecomment-1'

        with patch.multiple(computer, quiet=quiet, framed=lambda _, output: output.write_bytes(b'framed'), load=lambda: dict(video=self.video),
                            preview=lambda film, gif: gif.write_bytes(b'gif'), store=lambda *_: 'c0ffee'):
            return computer.post(PULL), comments

    def test_a_public_repository_gets_a_player(self):
        result, [(attached, body)] = self.post()
        self.assertEqual((result['shown'], attached), ('player', True))
        self.assertIn('\n\n![](walkthrough.mp4)\n\n', body)
        self.assertIn('✅ `1:01` Greets @\u200bada — \\<b\\>ok\\</b\\>', body)

    def test_a_private_repository_never_uploads(self):
        result, [(attached, body)] = self.post(private=True)
        self.assertEqual((result['shown'], attached), ('preview', False))
        self.assertIn('https://github.com/acme/shop/raw/c0ffee/walkthrough.mp4', body)

    def test_a_refused_upload_becomes_a_preview(self):
        result, comments = self.post(upload_error='upload failed; no comment was posted')
        self.assertEqual([attached for attached, _ in comments], [True, False])
        self.assertIn('no comment was posted', result['playerRefused'])

    def test_an_unclear_failure_is_not_posted_twice(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.post(upload_error='connection reset')


class Act(unittest.TestCase):
    def test_nothing_is_sent_when_the_screen_changed(self):
        with tempfile.NamedTemporaryFile() as seen:
            sent = []

            def rpc(_, method, arguments):
                sent.append(method)
                return dict(id='lease', observationId='now')

            with patch.multiple(computer, rpc=rpc, service=lambda: None, load=lambda: dict(seen=seen.name),
                                keep=lambda _: dict(screen='new.png'), same_screen=lambda *_: False):
                result = computer.act([dict(kind='click', x=1, y=1)])
            self.assertEqual(result['status'], 'not_started')
            self.assertEqual(sent, ['acquire', 'observe', 'release'])


if __name__ == '__main__':
    unittest.main()
