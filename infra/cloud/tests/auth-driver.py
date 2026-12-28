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

    def check_setup_token(self,exit_status,answer):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);home=root/'profile';home.mkdir();fake=root/'claude'
            fake.write_text(f'#!/bin/sh\ncat <<"END"\n{answer}\nEND\nexit {exit_status}\n');fake.chmod(0o700)
            with patch.dict(os.environ,{'ZUSE_AUTH_CLAUDE_BINARY':str(fake)}):
                return driver.verify_key('claude','setup-token','sk-ant-oat01-te st\n',home,driver.isolated_environment(home))

    def test_a_setup_token_fails_by_reason_and_a_used_up_plan_is_no_failure(self):
        def refused(status):
            return json.dumps({'type':'result','subtype':'success','is_error':True,'api_error_status':status,'result':'API Error'})
        works=json.dumps({'type':'result','subtype':'success','is_error':False,'result':'OK'})
        for exit_status,answer in [(0,works),(1,refused(429))]:
            self.assertTrue(self.check_setup_token(exit_status,answer))
        for answer,code in [(refused(401),'auth_token_rejected'),(refused(403),'auth_token_rejected'),
                            (refused(529),'auth_verification_failed'),(refused(None),'auth_verification_failed'),
                            ('not json','auth_verification_failed')]:
            with self.assertRaises(driver.AuthFailure) as failure:
                self.check_setup_token(1,answer)
            self.assertEqual(str(failure.exception),code)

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



FAKE_AGY = r"""#!/usr/bin/env python3
# Stands in for `agy acp --login`: same prompt, reads the pasted code from its
# terminal, writes a token file when the code is right.
import json, os, sys
from pathlib import Path
assert sys.argv[1:] == ['acp', '--login'], sys.argv
assert os.isatty(0) and os.isatty(1)
gemini = Path(os.environ['GEMINI_HOME'])
record = Path(RECORD)
record.write_text(json.dumps({'gemini': str(gemini), 'autoUpdate': os.environ.get('AGY_CLI_DISABLE_AUTO_UPDATE'),
    'tmp': os.environ.get('TMPDIR'), 'leaked': sorted(k for k in os.environ if k in ('OPENAI_API_KEY','GEMINI_API_KEY','BOXD_API_KEY','HTTPS_PROXY'))}))
def prompt():
    print('Open this link in a browser to log in with Google:')
    print('  https://accounts.google.com/o/oauth2/auth?access_type=offline&client_id=fixture&code_challenge=x&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&scope=openid')
    print('Then paste the authorization code, or the full URL of the page you land on, and press Enter:', flush=True)
prompt()
for line in sys.stdin:
    code = line.strip()
    if code == 'fixture-code':
        target = gemini / TOKEN_PATH
        target.parent.mkdir(parents=True, exist_ok=True)
        claims = 'eyJzdWIiOiJnb29nbGUtc3ViamVjdCIsImVtYWlsIjoicGVyc29uQGV4YW1wbGUudGVzdCJ9'
        target.write_text(json.dumps({'token': {'access_token': 'fixture-access', 'refresh_token': 'fixture-refresh', 'id_token': 'h.' + claims + '.s'}}))
        print('Logged in.', flush=True)
        sys.exit(0)
    print('That code did not work.', flush=True)
    prompt()
sys.exit(3)
"""


class AntigravitySignInTest(unittest.TestCase):
    def run_sign_in(self, code, token_path=None, request_path='antigravity-cli/antigravity-oauth-token'):
        root = Path(tempfile.mkdtemp(prefix='agy-test-'))
        self.addCleanup(lambda: __import__('shutil').rmtree(root, ignore_errors=True))
        fake = root / 'agy'
        record = root / 'record.json'
        # agy only sees the isolated environment, so the fixture's settings
        # are written into the fake itself.
        fake.write_text(FAKE_AGY.replace('RECORD', repr(str(record)), 1).replace(
            'TOKEN_PATH', repr(token_path or 'antigravity-cli/antigravity-oauth-token'), 1))
        fake.chmod(0o700)
        scratch = root / 'scratch'
        scratch.mkdir(mode=0o700)
        env = {'PATH': os.environ.get('PATH', '/usr/bin:/bin'), 'ZUSE_AUTH_ANTIGRAVITY_BINARY': str(fake),
               'TMPDIR': str(scratch), 'OPENAI_API_KEY': 'wrong',
               'GEMINI_API_KEY': 'wrong', 'BOXD_API_KEY': 'infrastructure', 'HTTPS_PROXY': 'https://wrong'}
        child = subprocess.Popen([sys.executable, str(SCRIPT)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 stderr=subprocess.PIPE, text=True, env=env)
        child.stdin.write(json.dumps({'agent': 'antigravity', 'method': 'google-sign-in', 'timeoutSeconds': 20,
                                      'tokenPath': request_path}) + '\n')
        child.stdin.flush()
        first = json.loads(child.stdout.readline())
        events = [first]
        if first['event'] == 'authorization-url':
            child.stdin.write(json.dumps({'event': 'authorization-code', 'code': code}) + '\n')
            child.stdin.flush()
            events.append(json.loads(child.stdout.readline()))
        child.stdin.close()
        child.wait(timeout=20)
        stderr = child.stderr.read()
        child.stdout.close()
        child.stderr.close()
        return events, scratch, json.loads(record.read_text()) if record.exists() else None, stderr

    def test_paste_code_sign_in_returns_agys_own_token_file_and_wipes_the_temporary_home(self):
        events, scratch, record, stderr = self.run_sign_in('  fixture-code  ')
        self.assertEqual(events[0]['event'], 'authorization-url')
        self.assertTrue(events[0]['verificationUrl'].startswith('https://accounts.google.com/o/oauth2/auth?'))
        self.assertNotIn('verificationCode', events[0])
        self.assertEqual(events[1]['event'], 'verified')
        credential = events[1]['credential']
        self.assertEqual(credential['method'], 'google-sign-in')
        self.assertEqual(credential['tokenFile']['tokenPath'], 'antigravity-cli/antigravity-oauth-token')
        self.assertEqual(json.loads(credential['tokenFile']['contents'])['token']['refresh_token'], 'fixture-refresh')
        self.assertEqual(credential['providerAccountId'], 'google-subject')
        self.assertEqual(credential['accountLabel'], 'person@example.test')
        self.assertIsNone(credential['expiresAt'])
        # agy ran in a private home inside the server's per-login folder, never
        # updated itself and saw none of the server's credentials.
        self.assertTrue(record['gemini'].startswith(str(scratch)))
        self.assertEqual(record['autoUpdate'], '1')
        self.assertEqual(record['leaked'], [])
        self.assertEqual(list(scratch.iterdir()), [])
        self.assertEqual(stderr, '')

    def test_token_written_elsewhere_in_the_app_folder_is_found_and_its_path_kept(self):
        events, scratch, _, _ = self.run_sign_in('fixture-code', token_path='antigravity-cli/auth/oauth-token.json')
        self.assertEqual(events[1]['credential']['tokenFile']['tokenPath'], 'antigravity-cli/auth/oauth-token.json')
        self.assertEqual(list(scratch.iterdir()), [])

    def test_rejected_code_fails_without_echoing_it_and_still_wipes_the_home(self):
        events, scratch, _, _ = self.run_sign_in('wrong-private-code')
        self.assertEqual(events[1], {'event': 'error', 'code': 'auth_code_rejected'})
        self.assertNotIn('wrong-private-code', json.dumps(events))
        self.assertEqual(list(scratch.iterdir()), [])

    def test_token_path_outside_the_app_folder_is_refused(self):
        events, scratch, _, _ = self.run_sign_in('fixture-code', request_path='../.ssh/id_rsa')
        self.assertEqual(events[0], {'event': 'error', 'code': 'auth_method_unsupported'})
        self.assertEqual(list(scratch.iterdir()), [])

    def test_google_url_accepts_only_googles_consent_page(self):
        prompt = '\nThen paste the authorization code, or the full URL of the page you land on, and press Enter:'
        self.assertIsNone(driver.google_url('Open https://accounts.google.com.attacker.example/o/oauth2/auth?x=1' + prompt))
        self.assertIsNone(driver.google_url('Open https://user:pw@accounts.google.com/o/oauth2/auth?x=1' + prompt))
        self.assertIsNone(driver.google_url('Open https://accounts.google.com/signin/other' + prompt))
        self.assertEqual(driver.google_url('Open \x1b[1mhttps://accounts.google.com/o/oauth2/auth?x=1\x1b[0m' + prompt),
                         'https://accounts.google.com/o/oauth2/auth?x=1')

    def test_google_sign_in_never_refreshes_on_the_server(self):
        result = subprocess.run([sys.executable, str(SCRIPT)], input=json.dumps({'agent': 'antigravity', 'method': 'google-sign-in', 'action': 'refresh', 'credential': {}}) + '\n',
                                capture_output=True, text=True)
        self.assertEqual(json.loads(result.stdout), {'event': 'error', 'code': 'auth_method_unsupported'})


if __name__=='__main__':unittest.main()
