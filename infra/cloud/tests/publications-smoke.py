#!/usr/bin/env python3
import contextlib
import importlib.util
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import os
from pathlib import Path
import tempfile
import threading
import unittest
from unittest.mock import patch
from urllib.request import Request, build_opener

spec = importlib.util.spec_from_file_location('smoke', Path(__file__).parents[1] / 'publications/smoke.py')
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class SmokeTests(unittest.TestCase):
    def setUp(self):
        self.requests = []
        requests = self.requests
        class Handler(BaseHTTPRequestHandler):
            def do_GET(self):
                requests.append((self.path, self.headers.get('Cookie')))
                self.send_response(302 if self.path == '/login' else 200)
                self.send_header('Location', '/leak')
                self.send_header('Cache-Control', 'no-store')
                self.end_headers()
                self.wfile.write(b'staging-output-marker')
            def log_message(self, *_):
                pass
        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        server = self.server
        class LocalOpener:
            def open(self, request, timeout):
                url = f'http://127.0.0.1:{server.server_port}' + request.selector
                return build_opener(smoke.NoRedirect()).open(Request(url, headers=dict(request.headers), method=request.method), timeout=timeout)
        self.opener = LocalOpener()
        self.temp = tempfile.TemporaryDirectory()
        self.cookie = Path(self.temp.name) / 'cookie'
        self.cookie.write_text('CF_Authorization=fixture-cookie')
        self.cookie.chmod(0o600)
        self.env = patch.dict(os.environ, {'TEST_COOKIE_FILE': str(self.cookie)})
        self.env.start()

    def tearDown(self):
        self.env.stop()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()
        self.temp.cleanup()

    def config(self, path='/', **values):
        return {'identities': {'owner': {'origin': 'https://test.example', 'cookieFileEnv': 'TEST_COOKIE_FILE'}}, 'cases': [{'stage': 'private', 'url': 'https://test.example' + path, 'identity': 'owner', 'statuses': [200], **values}]}

    def test_authenticated_body_headers_and_no_secret_output(self):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(smoke.run(self.config(contains='staging-output-marker', responseHeaders={'Cache-Control': 'no-store'}), 'private', self.opener), 0)
            self.assertEqual(smoke.run(self.config(contains='different-version'), 'private', self.opener), 1)
        self.assertNotIn('fixture-cookie', output.getvalue())
        self.assertEqual(self.requests[0], ('/', 'CF_Authorization=fixture-cookie'))

    def test_redirect_is_checked_without_forwarding_credentials(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(smoke.run(self.config('/login', statuses=[302]), 'private', self.opener), 0)
            self.assertEqual(smoke.run(self.config('/login'), 'private', self.opener), 1)
        self.assertTrue(all(path == '/login' for path, _ in self.requests))

    def test_origin_and_private_file_enforced_before_request(self):
        config = self.config()
        config['cases'][0]['url'] = 'https://other.example/'
        with self.assertRaises(ValueError):
            smoke.run(config, 'private', self.opener)
        self.cookie.chmod(0o644)
        with self.assertRaises(ValueError):
            smoke.run(self.config(), 'private', self.opener)
        with self.assertRaises(ValueError):
            smoke.run(self.config(), 'unknown', self.opener)
        self.assertEqual(self.requests, [])


if __name__ == '__main__':
    unittest.main()
