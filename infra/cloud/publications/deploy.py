#!/usr/bin/env python3
"""Build the publications Worker; remote changes require --deploy.

Reads the existing ZUSE_CLOUD_PREVIEW_CONFIG_FILE JSON (token, accountId,
zoneId, baseDomain, accessTeamName, publicationWorkerService) and a raw server
runtime env file (CLOUD_PUBLICATION_DOMAIN, CLOUD_PUBLICATION_R2_BUCKET,
CLOUD_PUBLICATION_EDGE_TOKEN, API_ISSUER). No env file is executed.

Dry run: python3 infra/cloud/publications/deploy.py --outdir /tmp/publications
Deploy: add --deploy --cloudflare-config /private/preview.json
        --server-config /private/runtime.env

CONTROL_TOKEN is the exact server CLOUD_PUBLICATION_EDGE_TOKEN. It is passed
through a temporary private JSON secrets file, never through an argument or a
printed command. Optional --control-token-file/--control-token-stdin must match
that server value. R2 S3 credentials for the API must be configured separately.
The deploy token needs R2 bucket read/write, Worker edit and zone read access.
Existing public buckets fail closed; this script never removes public access,
custom domains, buckets or other resources. Per-publication Worker Custom
Domains are attached by the control plane when an output is published. No
wildcard route, DNS record or Access application is created here.
"""
import argparse
import hmac
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.error
import urllib.request
from urllib.parse import urlsplit

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
APP = ROOT / 'apps/web-solid'
BUN_VERSION = '1.4.4'
API_ORIGIN = 'https://api.cloudflare.com/client/v4'


class DeployError(Exception):
    pass


def require(condition, message):
    if not condition:
        raise DeployError(message)


def read_config(path):
    if path is None:
        return {}
    text = Path(path).read_text()
    if text.lstrip().startswith('{'):
        value = json.loads(text)
        require(isinstance(value, dict), 'Configuration must be an object')
        return value
    result = {}
    for line in text.splitlines():
        if not line.strip() or line.lstrip().startswith('#'):
            continue
        key, separator, value = line.partition('=')
        require(separator and re.fullmatch(r'[A-Z][A-Z0-9_]*', key) and key not in result,
                'Invalid or duplicate raw environment setting')
        result[key] = value
    return result


def hostname(value):
    require(isinstance(value, str) and len(value) <= 253 and re.fullmatch(
        r'(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}', value),
        'Use a lowercase DNS hostname without a scheme, port or path')
    return value


def origin(value):
    require(isinstance(value, str), 'CONTROL_ORIGIN must be an HTTPS origin')
    parsed = urlsplit(value)
    require(parsed.scheme == 'https' and parsed.hostname and not parsed.username
            and not parsed.password and parsed.path in ('', '/') and not parsed.query
            and not parsed.fragment and parsed.port in (None, 443),
            'CONTROL_ORIGIN must be an HTTPS origin without credentials or a path')
    hostname(parsed.hostname)
    return 'https://' + parsed.hostname


def settings(args):
    cf = read_config(args.cloudflare_config)
    server = read_config(args.server_config)
    account = cf.get('accountId', cf.get('CLOUDFLARE_ACCOUNT_ID', '0' * 32))
    zone = cf.get('zoneId', cf.get('CLOUDFLARE_ZONE_ID', '0' * 32))
    token = cf.get('token', cf.get('CLOUDFLARE_API_TOKEN', ''))
    domain = args.domain or server.get('CLOUD_PUBLICATION_DOMAIN') or cf.get('baseDomain') or 'example.com'
    hostname(domain)
    require(not cf.get('baseDomain') or domain == cf['baseDomain'],
            'Publication domain must match the preview configuration baseDomain')
    require(not server.get('CLOUD_PUBLICATION_DOMAIN') or domain == server['CLOUD_PUBLICATION_DOMAIN'],
            'Publication domain must match CLOUD_PUBLICATION_DOMAIN')
    issuer = origin(args.control_origin or server.get('API_ISSUER') or 'https://api.example.com')
    team = args.access_team_domain or ('https://' + cf['accessTeamName'] + '.cloudflareaccess.com'
                                        if cf.get('accessTeamName') else 'https://team.cloudflareaccess.com')
    team = origin(team)
    require(re.fullmatch(r'https://[a-z0-9-]+\.cloudflareaccess\.com', team),
            'ACCESS_TEAM_DOMAIN must be a Cloudflare Access team origin')
    bucket = args.bucket or server.get('CLOUD_PUBLICATION_R2_BUCKET') or 'zuse-publications'
    require(isinstance(bucket, str) and re.fullmatch(r'[a-z0-9][a-z0-9-]{1,61}[a-z0-9]', bucket),
            'Invalid dedicated R2 bucket name')
    service = cf.get('publicationWorkerService') or 'zuse-publications'
    require(isinstance(service, str) and re.fullmatch(r'[a-z0-9][a-z0-9-]{0,62}', service),
            'Invalid publication Worker service name')
    require(all(isinstance(value, str) and re.fullmatch(r'[0-9a-f]{32}', value)
                for value in (account, zone)), 'Invalid Cloudflare accountId or zoneId')
    require(not server.get('CLOUD_PUBLICATION_R2_BUCKET') or bucket == server['CLOUD_PUBLICATION_R2_BUCKET'],
            'R2 bucket must match CLOUD_PUBLICATION_R2_BUCKET')
    edge_token = server.get('CLOUD_PUBLICATION_EDGE_TOKEN', '')
    if args.deploy:
        require(args.cloudflare_config and args.server_config,
                '--deploy requires the existing Cloudflare config and server runtime config files')
        require(isinstance(token, str) and token and not any(c in token for c in '\r\n\0')
                and account != '0' * 32 and zone != '0' * 32,
                'Cloudflare token, accountId and zoneId are required for deployment')
        require(server.get('CLOUD_PUBLICATION_DOMAIN') and server.get('CLOUD_PUBLICATION_R2_BUCKET')
                and server.get('API_ISSUER') and cf.get('accessTeamName'),
                'Deployment requires domain, dedicated bucket, API issuer and Access team configuration')
        require(issuer == origin(server['API_ISSUER'])
                and team == origin('https://' + cf['accessTeamName'] + '.cloudflareaccess.com'),
                'Worker control origin and Access team must match the server and preview configuration')
        require(isinstance(edge_token, str) and edge_token and edge_token.isascii()
                and not any(c in edge_token for c in '\r\n\0'),
                'Server CLOUD_PUBLICATION_EDGE_TOKEN is required')
        supplied = None
        if args.control_token_file:
            supplied = Path(args.control_token_file).read_text().rstrip('\r\n')
        elif args.control_token_stdin:
            supplied = sys.stdin.read().rstrip('\r\n')
        if supplied is not None:
            require(hmac.compare_digest(supplied, edge_token),
                    'CONTROL_TOKEN must equal the server CLOUD_PUBLICATION_EDGE_TOKEN')
    return dict(account=account, zone=zone, token=token, domain=domain, issuer=issuer,
                team=team, bucket=bucket, service=service, edge_token=edge_token)


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Cloudflare:
    def __init__(self, token):
        self.token = token
        self.opener = urllib.request.build_opener(NoRedirect())

    def request(self, method, path, data=None, missing=False):
        encoded = None if data is None else json.dumps(data).encode()
        request = urllib.request.Request(API_ORIGIN + path, data=encoded, method=method,
            headers={'Authorization': 'Bearer ' + self.token, 'Content-Type': 'application/json'})
        try:
            with self.opener.open(request, timeout=30) as response:
                raw = response.read(2 * 1024 * 1024 + 1)
        except urllib.error.HTTPError as error:
            if missing and error.code == 404:
                return None
            raise DeployError(f'Cloudflare request failed (HTTP {error.code})') from None
        except (urllib.error.URLError, TimeoutError):
            raise DeployError('Cloudflare request failed; check connectivity and API permissions') from None
        require(len(raw) <= 2 * 1024 * 1024, 'Cloudflare response exceeded the size limit')
        reply = json.loads(raw)
        require(isinstance(reply, dict) and reply.get('success') is True and 'result' in reply,
                'Cloudflare request did not succeed')
        return reply['result']


def private_bucket(api, config):
    """Provision only a missing bucket, then fail closed on either public access path.

    API contracts: https://developers.cloudflare.com/api/resources/r2/subresources/buckets/subresources/domains/
    """
    zone = api.request('GET', '/zones/' + config['zone'])
    require(zone.get('name') == config['domain'] and zone.get('account', {}).get('id') == config['account'],
            'Cloudflare zone does not match the publication domain and account')
    base = '/accounts/' + config['account'] + '/r2/buckets'
    path = base + '/' + config['bucket']
    bucket = api.request('GET', path, missing=True)
    if bucket is None:
        bucket = api.request('POST', base, {'name': config['bucket']})
    require(isinstance(bucket, dict) and bucket.get('name') == config['bucket'],
            'The R2 bucket identity could not be verified')
    managed = api.request('GET', path + '/domains/managed')
    custom = api.request('GET', path + '/domains/custom')
    require(isinstance(managed, dict) and managed.get('enabled') is False,
            'R2 managed public access is enabled or unverified; deployment stopped')
    domains = custom.get('domains') if isinstance(custom, dict) else None
    require(isinstance(domains, list) and len(domains) <= 1000
            and all(isinstance(row, dict) and row.get('enabled') is False for row in domains),
            'R2 custom-domain public access is enabled or unverified; deployment stopped')


def run(command, *, env, input=None):
    try:
        result = subprocess.run(command, env=env, input=input, capture_output=True,
                                text=True, check=False, timeout=180)
    except (OSError, subprocess.TimeoutExpired):
        raise DeployError('Build tool could not run; use pinned Bun and installed web dependencies') from None
    require(result.returncode == 0, 'Build tool failed; verify configuration and local pinned dependencies')
    return result.stdout.strip()


def package(config, outdir, bun, *, deploy=False, runner=run, api=None):
    outdir = Path(outdir).resolve()
    outdir.mkdir(parents=True, exist_ok=True)
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('CLOUDFLARE_', 'CF_'))
           and key not in ('CONTROL_TOKEN', 'CLOUD_PUBLICATION_EDGE_TOKEN')}
    env.update(CI='true', WRANGLER_SEND_METRICS='false')
    require(runner([bun, '--version'], env=env) == BUN_VERSION,
            'Use the repository pinned Bun ' + BUN_VERSION)
    pinned = json.loads((APP / 'package.json').read_text())['devDependencies']['wrangler']
    installed = APP / 'node_modules/wrangler/package.json'
    require(installed.exists() and json.loads(installed.read_text())['version'] == pinned,
            'Install apps/web-solid dependencies from the frozen Bun lockfile first')
    template = json.loads((HERE / 'wrangler.jsonc').read_text())
    template.update(name=config['service'], main='worker.mjs', account_id=config['account'],
                    workers_dev=False, preview_urls=False,
                    r2_buckets=[dict(binding='PUBLICATIONS', bucket_name=config['bucket'])],
                    vars=dict(CONTROL_ORIGIN=config['issuer'], ACCESS_TEAM_DOMAIN=config['team']))
    for key in ('routes', 'route', 'secrets'):
        template.pop(key, None)
    shutil.copyfile(HERE / 'worker.mjs', outdir / 'worker.mjs')
    configuration = outdir / 'wrangler.json'
    configuration.write_text(json.dumps(template, indent=2) + '\n')
    command = [bun, str(APP / 'node_modules/wrangler/bin/wrangler.js'), 'deploy',
               '--config', str(configuration), '--outdir', str(outdir / 'bundle'), '--no-autoconfig']
    with tempfile.TemporaryDirectory(prefix='zuse-publications-private-') as temporary:
        env['WRANGLER_LOG_PATH'] = str(Path(temporary) / 'wrangler.log')
        # Every invocation builds and validates locally before making remote changes.
        runner(command + ['--dry-run'], env=env)
        if deploy:
            require(api is not None, 'Cloudflare API client is required for deployment')
            private_bucket(api, config)
            secrets = Path(temporary) / 'secrets.json'
            descriptor = os.open(secrets, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            with os.fdopen(descriptor, 'w') as target:
                json.dump({'CONTROL_TOKEN': config['edge_token']}, target)
            env['CLOUDFLARE_API_TOKEN'] = config['token']
            env['CLOUDFLARE_ACCOUNT_ID'] = config['account']
            runner(command + ['--secrets-file', str(secrets)], env=env)
    return dict(status='deployed' if deploy else 'dry-run', worker=config['service'],
                bucket=config['bucket'], publicationDomain=config['domain'],
                bundle=str(outdir / 'bundle'), config=str(configuration), remoteChanges=deploy)


def parser():
    result = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    result.add_argument('--deploy', action='store_true', help='Create a missing private bucket and deploy the Worker')
    result.add_argument('--cloudflare-config', type=Path,
                        default=os.environ.get('ZUSE_CLOUD_PREVIEW_CONFIG_FILE'), help='Existing preview JSON configuration')
    result.add_argument('--server-config', type=Path, help='Existing raw server runtime env file')
    result.add_argument('--outdir', type=Path, help='Standalone source, generated config and compiled bundle directory')
    result.add_argument('--bun', default=os.environ.get('BUN_BIN', 'bun'), help='Bun 1.4.4 executable')
    result.add_argument('--domain', help='Publication domain (must match configured baseDomain)')
    result.add_argument('--bucket', help='Dedicated private R2 bucket name')
    result.add_argument('--control-origin', help='HTTPS control plane origin')
    result.add_argument('--access-team-domain', help='HTTPS Cloudflare Access team origin')
    secret = result.add_mutually_exclusive_group()
    secret.add_argument('--control-token-file', type=Path, help='Optional secret file; must match the server edge token')
    secret.add_argument('--control-token-stdin', action='store_true', help='Read matching edge token from standard input')
    return result


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        config = settings(args)
        outdir = args.outdir or Path(tempfile.mkdtemp(prefix='zuse-publications-worker-'))
        report = package(config, outdir, args.bun, deploy=args.deploy,
                         api=Cloudflare(config['token']) if args.deploy else None)
        print(json.dumps(report, indent=2))
        return 0
    except Exception as error:
        # Never print configuration values, HTTP bodies or child-process output.
        message = str(error) if isinstance(error, DeployError) else 'Configuration or build dependency could not be read'
        print('publications: ' + message, file=sys.stderr)
        return 1


if __name__ == '__main__':
    raise SystemExit(main())
