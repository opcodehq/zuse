#!/usr/bin/env python3
"""Verify deployed preview/publication URLs without printing credentials or bodies.

Run a named stage after changing sharing, visibility, or computer lifecycle state.
Cookie files contain the Cookie header from a real browser login for that origin.
They are scoped to an exact origin; redirects never receive credentials.
"""
import argparse
import json
import os
from pathlib import Path
import stat
import sys
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from urllib.request import Request, build_opener, HTTPRedirectHandler


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


def origin(url):
    value = urlsplit(url)
    if value.scheme != 'https' or not value.hostname or value.username or value.password or value.fragment:
        raise ValueError('URLs must use HTTPS without credentials or fragments')
    return f'https://{value.netloc}'


def run(config, stage, opener=None):
    opener = opener or build_opener(NoRedirect())
    cases = [case for case in config['cases'] if case['stage'] == stage]
    if not cases:
        raise ValueError('No cases for requested stage')
    identities = config.get('identities', {})
    failures = 0
    for index, case in enumerate(cases, 1):
        headers = {}
        if identity := case.get('identity'):
            credential = identities[identity]
            if origin(case['url']) != origin(credential['origin']):
                raise ValueError('Identity origin does not match request origin')
            path = Path(os.environ[credential['cookieFileEnv']])
            if not stat.S_ISREG(path.stat().st_mode) or path.stat().st_mode & 0o077:
                raise ValueError('Cookie files must be regular files readable only by their owner')
            cookie = path.read_text().strip()
            if not cookie or '\r' in cookie or '\n' in cookie:
                raise ValueError('Invalid cookie file')
            headers['Cookie'] = cookie
        origin(case['url'])
        for key, value in case.get('headers', {}).items():
            if key.lower() not in {'range', 'if-none-match'}:
                raise ValueError('Only range and conditional test headers are allowed')
            headers[key] = value
        method = case.get('method', 'GET')
        if method not in {'GET', 'HEAD'}:
            raise ValueError('Smoke checks are read-only')
        ok = False
        try:
            try:
                response = opener.open(Request(case['url'], headers=headers, method=method), timeout=30)
            except HTTPError as error:
                response = error
            with response:
                body = response.read(1024 * 1024 + 1)
                ok = response.status in case['statuses']
                if 'contains' in case:
                    ok = ok and len(body) <= 1024 * 1024 and case['contains'].encode() in body
                for key, value in case.get('responseHeaders', {}).items():
                    ok = ok and response.headers.get(key) == value
        except (URLError, TimeoutError, OSError):
            pass
        # Never print response bodies, headers, URLs, exception text or identity files.
        print(f"{'PASS' if ok else 'FAIL'} case {index}")
        failures += not ok
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--config', required=True)
    parser.add_argument('--stage', required=True)
    args = parser.parse_args()
    try:
        failures = run(json.loads(Path(args.config).read_text()), args.stage)
    except (ValueError, KeyError, OSError, TypeError):
        print('Invalid configuration or unavailable private credential file', file=sys.stderr)
        return 2
    return int(bool(failures))


if __name__ == '__main__':
    sys.exit(main())
