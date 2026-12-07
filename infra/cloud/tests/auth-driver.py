#!/usr/bin/env python3
import base64
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

SCRIPT=Path(__file__).resolve().parents[1]/'auth-driver.py'
spec=importlib.util.spec_from_file_location('auth_driver',SCRIPT)
driver=importlib.util.module_from_spec(spec);spec.loader.exec_module(driver)


class AuthorityDriverTest(unittest.TestCase):
    def test_refresh_preserves_rotation_even_when_later_account_read_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);home=root/'profile';home.mkdir();fake=root/'codex'
            fake.write_text('''#!/usr/bin/env python3
import sys,json,os,base64,time
from pathlib import Path
for line in sys.stdin:
 request=json.loads(line)
 if request.get('id')==1: print(json.dumps({'id':1,'result':{}}),flush=True)
 elif request.get('id')==2:
  path=Path(os.environ['CODEX_HOME'])/'auth.json';record=json.loads(path.read_text())
  claims=base64.urlsafe_b64encode(json.dumps({'exp':int(time.time())+3600}).encode()).decode().rstrip('=')
  record['tokens']['access_token']='header.'+claims+'.signature';record['tokens']['refresh_token']='rotated-test-refresh'
  path.write_text(json.dumps(record));print(json.dumps({'id':2,'error':{'message':'private vendor diagnostic'}}),flush=True)
''');fake.chmod(0o700)
            original={'refreshToken':'old-test-refresh','nativeAuth':{'tokens':{'access_token':'old','refresh_token':'old-test-refresh','account_id':'test-account'}}}
            env=driver.isolated_environment(home)
            with patch.dict(os.environ,{'ZUSE_AUTH_CODEX_BINARY':str(fake)}):
                refreshed=driver.refresh_native('codex',original,home,env)
            self.assertEqual(refreshed['refreshToken'],'rotated-test-refresh')
            self.assertEqual(refreshed['providerAccountId'],'test-account')

    def test_challenges_do_not_allow_foreign_hosts_or_credential_urls(self):
        for url in ['https://attacker.example/device','https://auth.openai.com.attacker.example/device','https://user:secret@auth.openai.com/device','https://auth.openai.com/device#secret']:
            with self.assertRaises(driver.AuthFailure):
                driver.parse_device_output('codex',f'Open {url}\nDevice code: ABCD-1234')
        self.assertIsNone(driver.parse_device_output('grok','No challenge yet'))

    def test_verification_cannot_inherit_another_accounts_credentials_or_proxy(self):
        with patch.dict(os.environ,{'OPENAI_API_KEY':'wrong','ANTHROPIC_API_KEY':'wrong','XAI_API_KEY':'wrong','HTTPS_PROXY':'https://wrong','CODEX_HOME':'/wrong','BOXD_API_KEY':'infrastructure'}):
            env=driver.isolated_environment(Path('/private/profile'))
        for name in ['OPENAI_API_KEY','ANTHROPIC_API_KEY','XAI_API_KEY','HTTPS_PROXY','BOXD_API_KEY']:
            self.assertNotIn(name,env)
        self.assertEqual(env['CODEX_HOME'],'/private/profile/.codex')

    def test_invalid_requests_return_static_errors_without_tracebacks_or_secret_echo(self):
        result=subprocess.run([sys.executable,str(SCRIPT)],input=json.dumps({'agent':'invalid-private-agent','method':'device-code','secret':'private-test-secret'}),capture_output=True,text=True)
        self.assertNotEqual(result.returncode,0)
        self.assertEqual(json.loads(result.stdout),{'event':'error','code':'auth_method_unsupported'})
        self.assertEqual(result.stderr,'')
        self.assertNotIn('private-test-secret',result.stdout)


if __name__=='__main__':unittest.main()
