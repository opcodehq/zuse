#!/usr/bin/env python3
"""Release orchestration fixtures, never live provider or agent certification."""
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
import sys
from types import SimpleNamespace
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / 'managed-base-release.py'
spec = importlib.util.spec_from_file_location('managed_base_release', SCRIPT)
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)


class ManagedBaseReleaseTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.driver = self.root / 'driver'
        self.driver.write_text('''#!/usr/bin/env python3
import json,os,sys,time
r=json.load(sys.stdin)
with open(os.environ['ZUSE_CERT_TRACE'],'a') as out: out.write(json.dumps(r)+'\\n')
mode=os.environ.get('ZUSE_CERT_FAILURE')
if r['action']=='case' and mode=='timeout': time.sleep(3)
print(json.dumps(dict(runId=r['runId'],provider=r['provider'],releaseSha256=r['releaseSha256'],
 agent=r.get('agent'),case=r.get('case'),diagnostic='private fixture output',
 status='failed' if mode=='case' and r['action']=='case' else 'passed',
 remainingResources=1 if mode=='cleanup' else 0)))
''')
        self.driver.chmod(0o700)
        self.trace = self.root / 'trace'
        self.previous = {key: os.environ.get(key) for key in ('ZUSE_CERT_TRACE', 'ZUSE_CERT_FAILURE')}
        os.environ['ZUSE_CERT_TRACE'] = str(self.trace)
        os.environ.pop('ZUSE_CERT_FAILURE', None)
        self.addCleanup(self.restore_env)
        self.release = self.root / 'release.json'
        self.value = dict(provider='boxd', releaseId='fixture-base', artifactId='immutable-fixture',
                          architecture='x86_64', manifest=dict(managedBase=True, credentialsRemoved=True, repositories=[]),
                          capabilities=dict(id='boxd'), harnesses=[dict(agent=a, version='1.0.0', sha256='a'*64) for a in tool.AGENTS])
        tool.write(self.release, self.value)
        self.report = self.root / 'report.json'
        self.args = SimpleNamespace(release=self.release, driver=self.driver, timeout=2, output=self.report)

    def restore_env(self):
        for key, value in self.previous.items():
            if value is None: os.environ.pop(key, None)
            else: os.environ[key] = value

    def test_context_copies_only_pinned_native_allowlist(self):
        root = self.root/'harnesses'
        entries = {a: dict(version='1.0.0', sha256=tool.sha(Path(sys.executable).resolve().read_bytes())) for a in tool.AGENTS}
        manifest = dict(schema=2, platform='linux-'+platform.machine(), adapterRevision='a'*40,
                        runtimeVersion='0.25.1', stateFormat='fixture', harnesses=entries)
        identifier = tool.sha(tool.canonical(manifest))
        source = root/'releases'/identifier
        source.mkdir(parents=True)
        for agent in tool.AGENTS:
            shutil.copyfile(Path(sys.executable).resolve(), source/agent)
            (source/agent).chmod(0o555)
        tool.write(source/'manifest.json', manifest)
        (source/'unexpected-secret').write_text('must never copy')
        (root/'.release-lock').touch()
        args = SimpleNamespace(harness_root=root, harness_release=identifier,
                               runtime_image='registry.example/runtime@sha256:'+'b'*64, output=self.root/'context')
        result = tool.context(args)
        self.assertEqual(result['status'], 'candidate-only')
        self.assertFalse((args.output/'harnesses'/'releases'/identifier/'unexpected-secret').exists())
        self.assertIn('USER 10001:10001', (args.output/'Dockerfile').read_text())
        args.output = self.root/'unsafe'
        args.runtime_image = 'registry.example/runtime:latest'
        with self.assertRaisesRegex(ValueError, 'immutable_runtime'): tool.context(args)


    def test_a_base_that_installs_agy_offers_antigravity(self):
        # 2026-12-20 staging: base 0c29160f installed agy 1.6.1, but its release
        # listed only claude, codex and grok, so every Antigravity chat was
        # refused managed_base_unavailable_for_agent.
        installer = (SCRIPT.parent / 'managed-base-install.sh').read_text()
        pin = tool.antigravity_pin(installer)
        self.assertEqual((pin['agent'], pin['version']), ('antigravity', '1.6.1'))
        self.assertRegex(pin['sha256'], '^[0-9a-f]{64}$')
        self.assertIn(f'agy_sha256={pin["sha256"]}', installer)
        catalog = pin['catalog']
        self.assertEqual(catalog['id'], 'antigravity')
        self.assertIn(catalog['defaultModel'], [m['id'] for m in catalog['models']])
        # An installer without agy offers no Antigravity; a half or doubled pin is refused.
        self.assertIsNone(tool.antigravity_pin('#!/bin/sh\nnode_version=24.22.3\n'))
        with self.assertRaisesRegex(ValueError, 'antigravity_pin_invalid'):
            tool.antigravity_pin('agy_version=1.6.1\n')
        with self.assertRaisesRegex(ValueError, 'antigravity_pin_ambiguous'):
            tool.antigravity_pin('agy_version=1.6.1\nagy_version=1.6.2\nagy_sha256=' + 'a' * 64 + '\n')

    def test_a_release_lists_the_three_pinned_harnesses_and_may_add_antigravity(self):
        harness = lambda agent: dict(agent=agent, sha256='a' * 64)
        release = dict(provider='boxd', releaseId='r', artifactId='a', architecture='x86_64',
                       manifest=dict(managedBase=True, credentialsRemoved=True, repositories=[]),
                       capabilities=dict(id='boxd'), harnesses=[harness(a) for a in tool.AGENTS])
        tool.validate_release(release)
        release['harnesses'].append(harness('antigravity'))
        tool.validate_release(release)
        for harnesses in ([harness('claude'), harness('codex'), harness('antigravity')],
                          [harness(a) for a in tool.AGENTS] + [harness('unknown')]):
            with self.assertRaisesRegex(ValueError, 'all_three_pinned_harnesses_required'):
                tool.validate_release(dict(release, harnesses=harnesses))

    def test_claude_catalog_sql_is_idempotent_and_backs_up_first(self):
        sql=tool.claude_catalog_sql(SimpleNamespace(schema='zuse_staging',backup_table='zz_backup_claude_catalog'))
        statements=sql.splitlines()
        self.assertEqual((statements[0],statements[-1]),('BEGIN;','COMMIT;'))
        # Lock, backup and update share one statement and one target set.
        change=next(l for l in statements if l.startswith('WITH targets AS'))
        self.assertLess(change.index('FOR UPDATE'),change.index('INSERT INTO zz_backup_claude_catalog'))
        self.assertLess(change.index('INSERT INTO zz_backup_claude_catalog'),change.index('UPDATE cloud_managed_bases'))
        self.assertIn('FROM targets t WHERE',change);self.assertIn("state='verified'",change);self.assertIn('IS DISTINCT FROM',change)
        self.assertNotIn('candidate_manifest',sql)
        self.assertIn(json.dumps(tool.claude_catalog(),sort_keys=True,separators=(',',':')),sql)
        for schema,table in (('bad;schema','zz_backup_x'),('zuse_staging','cloud_managed_bases'),('zuse_staging','zz_backup_x;drop')):
            with self.subTest(schema=schema,table=table),self.assertRaisesRegex(ValueError,'zz_backup'):
                tool.claude_catalog_sql(SimpleNamespace(schema=schema,backup_table=table))

if __name__ == '__main__': unittest.main()
