#!/usr/bin/env python3
"""Operator-side release driver. See UPDATE_ROLLOUT.md. No machine lifecycle calls."""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
import uuid


LEGACY = 'codex-claude-grok-candidate-v1'


def run(*args, env=None):
    return subprocess.check_output(args, text=True, env=env, timeout=120).strip()


def dispatch(workflow, inputs, revision):
    token = uuid.uuid4().hex
    run('gh', 'workflow', 'run', workflow, '--ref', 'main', '-f', 'environment=staging',
        '-f', f'ship_id={token}', *inputs)
    run_id = None
    for _ in range(360):
        time.sleep(15)
        if not run_id:
            records = json.loads(run('gh', 'run', 'list', '--workflow', workflow, '--branch', 'main',
                                     '--event', 'workflow_dispatch', '--json', 'databaseId,displayTitle,headSha'))
            match = next((r for r in records if r['displayTitle'].endswith(token)), None)
            if not match:
                continue
            if match['headSha'] != revision:
                raise SystemExit('main changed; refusing to register another revision')
            run_id = str(match['databaseId'])
            print('Waiting for signed artifacts and both uploads, run', run_id, flush=True)
        status = json.loads(run('gh', 'run', 'view', run_id, '--json', 'status,conclusion'))
        if status['status'] == 'completed':
            if status['conclusion'] != 'success':
                raise SystemExit('Release workflow did not succeed')
            return run_id
    raise SystemExit('Workflow deadline reached; no registration')


def check_staging(db, runtime, agent, sha, workspace):
    # Require the designated test computer, not a historical success elsewhere.
    if runtime:
        query = """SELECT u.state='committed' AND w.request_config#>>'{runtimeRelease,sha256}'=%s
                   AND w.request_config#>>'{runtimeRelease,provisional}' IS DISTINCT FROM 'true'
                   FROM zuse_rust_runtime_updates u JOIN api_cloud_workspaces w USING(workspace_id)
                   WHERE u.workspace_id=%s AND u.target_sha256=%s AND w.state='ready' AND w.runtime_state='online'"""
        args = (sha, workspace, sha)
    else:
        query = """SELECT u.state='adopted' AND b.sha256=%s
                   FROM zuse_rust_harness_updates u JOIN api_cloud_workspaces w USING(workspace_id)
                   JOIN zuse_rust_harness_bindings b USING(workspace_id,agent)
                   WHERE u.workspace_id=%s AND u.target_sha256=%s AND u.agent=%s
                   AND w.state='ready' AND w.runtime_state='online'"""
        args = (sha, workspace, sha, agent)
    for _ in range(120):
        if db.execute(query, args).fetchone() == (True,):
            return
        time.sleep(15)
    raise SystemExit('No matching online staging attestation within 30 min; not promoting')


def release(args):
    import psycopg
    # Never forward operator URLs to gh or a certification subprocess.
    staging = os.environ.pop('ZUSE_STAGING_RELEASE_DATABASE_URL')
    production = os.environ.pop('ZUSE_PRODUCTION_RELEASE_DATABASE_URL')
    workspace = os.environ['ZUSE_RELEASE_STAGING_WORKSPACE']
    certify = os.environ['ZUSE_RELEASE_CERTIFY']
    if not workspace or not os.path.isabs(certify) or not os.access(certify, os.X_OK):
        raise SystemExit('Configure an existing test computer and certification executable')
    for url, schema in [(staging, 'zuse_staging'), (production, 'zuse_production')]:
        with psycopg.connect(url) as db:
            if db.execute('SELECT current_schema()').fetchone() != (schema,):
                raise SystemExit(f'Operator connection must select {schema}')
    runtime = args.kind == 'runtime'
    name, field = ('runtime-release', 'release') if runtime else ('harness-bundle', 'bundle')
    revision = run('gh', 'api', 'repos/{owner}/{repo}/commits/main', '--jq', '.sha')
    inputs = []
    if runtime:
        if not re.fullmatch('[a-f0-9]{8,40}', args.version) or not revision.startswith(args.version):
            raise SystemExit('Runtime revision must match current main')
    else:
        if not re.fullmatch(r'\d+\.\d+\.\d+', args.version):
            raise SystemExit('Exact CLI version required')
        readers = list(args.reader)
        if (args.kind, args.version) == ('codex', '0.177.3'):
            readers.append(LEGACY)
        inputs = ['-f', 'agent=' + args.kind, '-f', 'version=' + args.version,
                  '-f', 'architecture=' + args.arch, '-f', 'reads_state_formats=' + ','.join(readers)]
    run_id = dispatch('cloud-' + name + '.yml', inputs, revision)
    with tempfile.TemporaryDirectory() as tmp:
        run('gh', 'run', 'download', run_id, '--pattern', 'cloud-' + name + '-*', '--dir', tmp)
        manifest, = Path(tmp).rglob(field + '.json')
        metadata = json.loads(manifest.read_text())[field]
        sha = metadata['sha256']
        if runtime:
            if not metadata['version'].endswith('+g' + revision[:12]):
                raise SystemExit('Unexpected runtime revision')
        elif (metadata['agent'], metadata['version'], metadata['architecture']) != (args.kind, args.version, args.arch) or not set(readers) <= set(metadata['readsStateFormats']):
            raise SystemExit('Unexpected CLI or missing state reader')

        def operator(url, *command):
            print(run('zuse-cloud-api', *command, env={**os.environ, 'ZUSE_CLOUD_RELEASE_DATABASE_URL': url}), flush=True)

        register = ('register-' + name, '--' + field, str(manifest), '--state', 'staging')
        operator(staging, *register)
        with psycopg.connect(staging, autocommit=True) as db:
            check_staging(db, runtime, args.kind, sha, workspace)
            subprocess.run([certify, workspace, args.kind, str(manifest)], check=True, timeout=1800)
            check_staging(db, runtime, args.kind, sha, workspace)
        operator(production, *register)
        operator(production, 'set-' + name + '-state', '--sha256', sha, '--state', 'stable')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('kind', choices=['runtime', 'codex', 'claude', 'grok'])
    parser.add_argument('version')
    parser.add_argument('--arch', choices=['x86_64', 'aarch64'], default='x86_64')
    parser.add_argument('--reader', action='append', default=[])
    options = parser.parse_args()
    if options.kind == 'runtime' and (options.arch != 'x86_64' or options.reader):
        parser.error('Runtime builder supports x86_64 and no CLI readers')
    release(options)
