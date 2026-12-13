#!/usr/bin/env python3
"""Production promotion, run only in the protected GitHub environment."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def promote():
    import psycopg
    kind, run, sha, state = (os.environ['UPDATE_' + key] for key in
                              ('KIND', 'BUILD_RUN', 'SHA256', 'STATE'))
    if kind not in ('runtime', 'harness') or state not in ('canary', 'stable'):
        raise ValueError('invalid promotion')
    if not re.fullmatch('[a-f0-9]{64}', sha) or not run.isdigit():
        raise ValueError('invalid release identity')
    # Never pass database credentials to gh or downloaded artifact tools.
    database = os.environ.pop('ZUSE_CLOUD_RELEASE_DATABASE_URL')
    result = json.loads(subprocess.check_output(
        ['gh', 'run', 'view', run, '--json', 'headBranch,event,conclusion,workflowName']))
    expected = 'Cloud runtime release' if kind == 'runtime' else 'Cloud harness bundle'
    if result != dict(headBranch='main', event='workflow_dispatch', conclusion='success', workflowName=expected):
        raise ValueError('not a successful main staging build')
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(['gh', 'run', 'download', run, '--name', 'signed-staging', '--dir', tmp], check=True)
        name, field, table = ('runtime-release', 'release', 'zuse_rust_runtime_releases') if kind == 'runtime' else (
            'harness-bundle', 'bundle', 'zuse_rust_harness_bundles')
        manifest = Path(tmp) / (field + '.json')
        if json.loads(manifest.read_text())[field]['sha256'] != sha:
            raise ValueError('artifact digest does not match requested release')
        subprocess.run(['python3', 'infra/cloud/' + name + '.py', 'upload', '--' + field,
                        str(manifest), '--artifact', tmp], check=True)
        with psycopg.connect(database) as db:
            if db.execute('SELECT current_schema()').fetchone() != ('zuse_production',):
                raise ValueError('production operator search path required')
            current = db.execute('SELECT state FROM ' + table + ' WHERE sha256=%s', (sha,)).fetchone()
            if state == 'stable' and current != ('canary',):
                raise ValueError('stable requires canary; no skipped promotion')
            if state == 'canary' and current not in (None, ('staging',)):
                raise ValueError('canary requires staging')
        env = {**os.environ, 'ZUSE_CLOUD_RELEASE_DATABASE_URL': database}
        api = 'target/release/zuse-cloud-api'
        if current is None:
            subprocess.run([api, 'register-' + name, '--' + field, str(manifest), '--state', 'staging'],
                           env=env, check=True)
        subprocess.run([api, 'set-' + name + '-state', '--sha256', sha, '--state', state], env=env, check=True)


if __name__ == '__main__':
    promote()
