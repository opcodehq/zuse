#!/usr/bin/env python3
"""Read-only staging checks for live previews and publications (see smoke.example.json).

Identities name owner-only (0600) files holding a browser login's Cookie header for
one site. Cookies never leave their site, redirects are not followed, and output
never includes URLs, bodies or cookies.

  python3 infra/cloud/publications/smoke.py --config /private/smoke.json --stage private
"""
import argparse
import json
import os
from pathlib import Path
import sys
from urllib.error import HTTPError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_):
        return None


def request(config, case):
    site = config['sites'][case['site']]
    base = urlsplit(site['url'])
    if base.scheme != 'https' or not base.hostname or base.username or base.password:
        raise ValueError('Sites must use HTTPS without credentials')
    path = case.get('path', '/')
    url = f'https://{base.netloc}{path}'
    if not path.startswith('/') or urlsplit(url).netloc != base.netloc:
        raise ValueError('Case paths must stay on their site')
    headers = dict(case.get('headers', {}))
    if {key.lower() for key in headers} - {'range', 'if-none-match'}:
        raise ValueError('Only range and conditional request headers are allowed')
    method = case.get('method', 'GET')
    if method not in ('GET', 'HEAD'):
        raise ValueError('Smoke checks are read-only')
    if 'as' in case:
        file = Path(os.environ[site['identities'][case['as']]])
        if file.stat().st_mode & 0o077:
            raise ValueError('Cookie files must be readable only by their owner')
        cookie = file.read_text().strip()
        if not cookie or '\r' in cookie or '\n' in cookie:
            raise ValueError('Invalid cookie file')
        headers['Cookie'] = cookie
    return Request(url, headers=headers, method=method)


def run(config, stage, opener=None):
    opener = opener or build_opener(NoRedirect())
    cases = [case for case in config['cases'] if case['stage'] == stage]
    if not cases:
        raise ValueError('No cases for requested stage')
    requests = [request(config, case) for case in cases]
    failures = 0
    for index, (case, outgoing) in enumerate(zip(cases, requests), 1):
        try:
            try:
                response = opener.open(outgoing, timeout=30)
            except HTTPError as error:
                response = error
            with response:
                ok = (response.status in case['statuses']
                      and case.get('contains', '').encode() in response.read(1024 * 1024)
                      and all(response.headers.get(key) == value for key, value in case.get('responseHeaders', {}).items()))
        except OSError:
            ok = False
        print(f"{'PASS' if ok else 'FAIL'} case {index}")
        failures += not ok
    return failures


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--config', required=True)
    parser.add_argument('--stage', required=True)
    args = parser.parse_args()
    try:
        failures = run(json.loads(Path(args.config).read_text()), args.stage)
    except (ValueError, KeyError, OSError, TypeError):
        print('Invalid configuration or unavailable private cookie file', file=sys.stderr)
        return 2
    return int(bool(failures))


if __name__ == '__main__':
    sys.exit(main())
