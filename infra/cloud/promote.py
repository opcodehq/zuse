#!/usr/bin/env python3
"""Production promotion, run only in the protected GitHub environment."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import sys


def require_approval(environment):
    rules = environment.get('protection_rules', [])
    if not any(
        rule.get('type') == 'required_reviewers' and rule.get('reviewers')
        for rule in rules
    ):
        raise ValueError(
            'production environment must require GitHub reviewer approval before promotion'
        )


# Base follows runtime (ROLL-10, internal-docs/base-follows-runtime.md): a
# runtime becomes stable only once a verified managed base boots it, the same
# rule `zuse-cloud-api set-runtime-release-state` enforces
# (runtime_release_stable_requires_base). Without one, every new computer runs
# its first turn on an older runtime and swaps in place only afterwards.
BASE_BOOTS_RUNTIME = (
    "EXISTS(SELECT 1 FROM cloud_managed_bases WHERE state='verified' "
    "AND runtime_manifest#>>'{manifest,commandAdmission,runtimeSha256}'=%s)"
)


def transition(database, table, sha, previous, target, require_base=False):
    import psycopg

    # The table comes exclusively from the component enum below. A retirement
    # concurrent with approval/upload must never be overwritten by promotion,
    # and a base retired meanwhile must not let a runtime through.
    guard = ' AND ' + BASE_BOOTS_RUNTIME if require_base else ''
    with psycopg.connect(database) as db:
        row = db.execute(
            'UPDATE '
            + table
            + " SET state=%s,updated_at=(extract(epoch from clock_timestamp())*1000)::bigint "
            'WHERE sha256=%s AND state=%s' + guard + ' RETURNING sha256',
            (target, sha, previous) + ((sha,) if require_base else ()),
        ).fetchone()
        if row != (sha,):
            raise ValueError('release state changed; refusing promotion')


def promote():
    import psycopg

    kind, run, sha, state = (
        os.environ['UPDATE_' + key] for key in ('KIND', 'BUILD_RUN', 'SHA256', 'STATE')
    )
    if kind not in ('runtime', 'harness') or state not in ('canary', 'stable'):
        raise ValueError('invalid promotion')
    if not re.fullmatch('[a-f0-9]{64}', sha) or (
        state == 'canary' and not run.isdigit()
    ):
        raise ValueError('invalid release identity')
    # Never pass database credentials to gh or downloaded artifact tools.
    database = os.environ.pop('ZUSE_CLOUD_RELEASE_DATABASE_URL')
    name, field, table = (
        ('runtime-release', 'release', 'zuse_rust_runtime_releases')
        if kind == 'runtime'
        else ('harness-bundle', 'bundle', 'zuse_rust_harness_bundles')
    )
    env = {**os.environ, 'ZUSE_CLOUD_RELEASE_DATABASE_URL': database}
    api = 'target/release/zuse-cloud-api'
    with psycopg.connect(database) as db:
        if db.execute('SELECT current_schema()').fetchone() != ('zuse_production',):
            raise ValueError('production operator search path required')
        if kind == 'runtime' and db.execute(
            "SELECT EXISTS(SELECT 1 FROM pg_constraint "
            "WHERE conrelid='zuse_rust_runtime_releases'::regclass "
            "AND contype='c' AND pg_get_constraintdef(oid) LIKE '%canary%')"
        ).fetchone() != (True,):
            raise ValueError('runtime canary migration required before promotion')
        current = db.execute(
            'SELECT state FROM ' + table + ' WHERE sha256=%s', (sha,)
        ).fetchone()
        stable_runtime = kind == 'runtime' and state == 'stable'
        baked = db.execute('SELECT ' + BASE_BOOTS_RUNTIME, (sha,)).fetchone() if stable_runtime else None
    if state == 'stable':
        if current != ('canary',):
            raise ValueError('stable requires canary; no skipped promotion')
        if stable_runtime and baked != (True,):
            raise ValueError('stable requires a verified base that boots this runtime; register the base first')
        # Canary already verified, uploaded and registered these signed bytes.
        # Promotion remains possible after the build artifact expires.
        transition(database, table, sha, 'canary', 'stable', require_base=stable_runtime)
        return
    if current not in (None, ('staging',)):
        raise ValueError('canary requires staging')
    result = json.loads(
        subprocess.check_output(
            [
                'gh',
                'run',
                'view',
                run,
                '--json',
                'headBranch,event,conclusion,workflowName',
            ]
        )
    )
    expected = 'Cloud runtime release' if kind == 'runtime' else 'Cloud harness bundle'
    if result != dict(
        headBranch='main',
        event='workflow_dispatch',
        conclusion='success',
        workflowName=expected,
    ):
        raise ValueError('not a successful main staging build')
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(
            ['gh', 'run', 'download', run, '--name', 'signed-staging', '--dir', tmp],
            check=True,
        )
        manifest = Path(tmp) / (field + '.json')
        if json.loads(manifest.read_text())[field]['sha256'] != sha:
            raise ValueError('artifact digest does not match requested release')
        # Verify signed metadata before any production upload or registration.
        # upload additionally checks compressed length and decompressed digest.
        subprocess.run(
            ['python3', 'infra/cloud/' + name + '.py', 'verify', '--' + field, str(manifest)],
            check=True,
        )
        subprocess.run(
            [
                'python3',
                'infra/cloud/' + name + '.py',
                'upload',
                '--' + field,
                str(manifest),
                '--artifact',
                tmp,
            ],
            check=True,
        )
        if current is None:
            subprocess.run(
                [
                    api,
                    'register-' + name,
                    '--' + field,
                    str(manifest),
                    '--state',
                    'staging',
                ],
                env=env,
                check=True,
            )
        transition(database, table, sha, 'staging', 'canary')


if __name__ == '__main__':
    if len(sys.argv) == 3 and sys.argv[1] == '--check-approval':
        require_approval(json.loads(Path(sys.argv[2]).read_text()))
    else:
        promote()
