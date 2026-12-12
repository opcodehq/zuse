#!/usr/bin/env python3
import contextlib
import importlib.util
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch
from urllib.request import Request, build_opener

HERE = Path(__file__).resolve().parents[1] / 'publications'
spec = importlib.util.spec_from_file_location('smoke', HERE / 'smoke.py')
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeTests(unittest.TestCase):
    def setUp(self):
        self.seen = seen = []

        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.path, self.headers.get('Cookie')))
                self.send_response(302 if self.path == '/login' else 200)
                self.send_header('Location', '/leak')
                self.send_header('Cache-Control', 'no-store')
                self.end_headers()
                self.wfile.write(b'staging-output-marker')

            def log_message(self, *_):
                pass

        server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)

        class LocalOpener:
            def open(self, request, timeout):
                local = Request(f'http://127.0.0.1:{server.server_port}{request.selector}', headers=dict(request.headers), method=request.method)
                return build_opener(smoke.NoRedirect()).open(local, timeout=timeout)

        self.opener = LocalOpener()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.cookie = Path(temp.name) / 'cookie'
        self.cookie.write_text('CF_Authorization=fixture-cookie')
        self.cookie.chmod(0o600)
        patcher = patch.dict(os.environ, {'TEST_COOKIE_FILE': str(self.cookie)})
        patcher.start()
        self.addCleanup(patcher.stop)

    def run_case(self, **case):
        config = {'sites': {'site': {'url': 'https://test.example/', 'identities': {'owner': 'TEST_COOKIE_FILE'}}},
                  'cases': [{'stage': 'check', 'site': 'site', 'as': 'owner', 'statuses': [200], **case}]}
        with contextlib.redirect_stdout(io.StringIO()) as output:
            failures = smoke.run(config, 'check', self.opener)
        self.assertNotIn('fixture-cookie', output.getvalue())
        return failures

    def test_cookie_marker_headers_and_unfollowed_redirects(self):
        self.assertEqual(self.run_case(contains='staging-output-marker', responseHeaders={'Cache-Control': 'no-store'}), 0)
        self.assertEqual(self.run_case(contains='different-version'), 1)
        self.assertEqual(self.run_case(path='/login', statuses=[302]), 0)
        self.assertEqual(self.seen, [('/', 'CF_Authorization=fixture-cookie')] * 2 + [('/login', 'CF_Authorization=fixture-cookie')])

    def test_unsafe_configuration_fails_before_any_request(self):
        for case in ({'path': '@other.example/'}, {'method': 'POST'}, {'headers': {'Cookie': 'x'}}):
            with self.assertRaises(ValueError):
                self.run_case(**case)
        self.cookie.chmod(0o644)
        with self.assertRaises(ValueError):
            self.run_case()
        self.assertEqual(self.seen, [])

    def test_example_configuration_is_valid(self):
        config = json.loads((HERE / 'smoke.example.json').read_text())
        with patch.dict(os.environ, {name: str(self.cookie) for site in config['sites'].values() for name in site['identities'].values()}):
            for case in config['cases']:
                smoke.request(config, case)


if __name__ == '__main__':
    unittest.main()
