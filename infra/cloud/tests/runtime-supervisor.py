#!/usr/bin/env python3
"""Private boot-owner integration with actual subprocesses, never model inference."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sqlite3
import signal
import socket
import stat
import threading
import subprocess
import sys
import tempfile
import time
import unittest

SCRIPT=Path(__file__).resolve().parents[1]/'runtime-supervisor.py'
spec=importlib.util.spec_from_file_location('runtime_supervisor',SCRIPT)
helper=importlib.util.module_from_spec(spec);spec.loader.exec_module(helper)
@unittest.skipUnless(sys.platform=='linux','Linux guest peer credentials')
class RuntimeSupervisorTest(unittest.TestCase):
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='zuse-supervisor-');self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name);self.data=self.root/'data';self.data.mkdir(mode=0o700)
        self.status=self.root/'status';self.status.mkdir(mode=0o700);self.checkout=self.root/'repo';self.checkout.mkdir()
        (self.checkout/'dirty').write_text('retained uncommitted work')
        self.launcher=self.root/'launch';self.launcher.write_text('''#!/usr/bin/env python3
import json,os,signal,sys,time
from pathlib import Path
# A requested shutdown: the real runtime exits 0 on a signal it was sent.
signal.signal(signal.SIGTERM,lambda *_:sys.exit(0))
signal.signal(signal.SIGUSR1,lambda *_:sys.exit(1))
assert not any(k in os.environ for k in ('BOXD_API_KEY','BOAT_API_KEY','ANTHROPIC_API_KEY','OPENAI_API_KEY','CLOUD_DATA_ENCRYPTION_KEY'))
assert __import__('sys').argv[1:]==['--foreground']
p=Path(os.environ['ZUSE_USER_DATA']);(p/'child.json').write_text(json.dumps({'pid':os.getpid(),'retained':os.environ['ZUSE_RUNTIME_RETAINED']}))
(p/'cloud-runtime-identity.json').write_text('{}')
if os.environ.get('ZUSE_RUNTIME_BOOT_TOKEN_FILE'):Path(os.environ['ZUSE_RUNTIME_BOOT_TOKEN_FILE']).unlink()
while True:time.sleep(.1)
''');self.launcher.chmod(0o700)
        self.binary=self.root/'runtime';self.binary.write_text('#!/bin/sh\nexit 0\n');self.binary.chmod(0o700)
        self.recovery=self.root/'recovery';self.recovery.mkdir(mode=0o700)
        self.recovery_launcher=self.root/'recovery-launch';self.recovery_launcher.write_text("#!/usr/bin/env python3\nimport os,sys,time,json\nfrom pathlib import Path\np=Path(os.environ['ZUSE_RECOVERY_STATUS_ROOT'])/sys.argv[1]\n(p/'child.json').write_text(json.dumps({'pid':os.getpid()}))\nwhile True:time.sleep(.1)\n");self.recovery_launcher.chmod(0o700)
        self.server=None;self.start()
        self.addCleanup(self.stop)
    def start(self):
        env=dict(os.environ,BOXD_API_KEY='must-not-reach-child',ANTHROPIC_API_KEY='must-not-reach-child')
        self.server=subprocess.Popen(['python3',str(SCRIPT),'--data-dir',str(self.data),'--workspace-root',str(self.checkout),'--status-dir',str(self.status),'--launcher',str(self.launcher),'--binary',str(self.binary),'--recovery-root',str(self.recovery),'--recovery-launcher',str(self.recovery_launcher),'serve'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,start_new_session=True)
        end=time.monotonic()+4
        while time.monotonic()<end:
            try:helper.rpc(self.data,{'version':1,'action':'ping'});return
            except (OSError,helper.Rejected):time.sleep(.01)
        self.fail('supervisor failed to start')
    def stop(self):
        if self.server and self.server.poll() is None:self.server.terminate();self.server.wait(timeout=8)
        if self.server and self.server.stderr:self.server.stderr.close()
    def request(self,operation='op-first',retained=False):
        r=dict(version=1,action='launch',operationId=operation,workspaceId='task',generation=2,storageIncarnationId='disk',apiUrl='http://127.0.0.1',retained=retained)
        if not retained:
            token=self.status/('rust-boot-'+operation);token.write_text('private-fixture-token');token.chmod(0o600);r['bootTokenFile']=str(token)
        return r
    def child(self):
        end=time.monotonic()+4
        while time.monotonic()<end:
            try:return json.loads((self.data/'child.json').read_text())
            except (OSError,ValueError):time.sleep(.01)
        self.fail('child not started')
    def test_separate_exec_delivery_survives_and_duplicate_does_not_spawn_or_replay(self):
        request=self.request();initial=helper.rpc(self.data,request);first=self.child()
        self.assertEqual(first['retained'],'false')
        # The original token has been consumed; an exact lost-ACK redelivery
        # must still be acknowledged without starting another runtime.
        duplicate=helper.rpc(self.data,request);self.assertEqual(initial['childPid'],duplicate['childPid'])
        code='import json,sys;sys.path.insert(0,sys.argv[1]);import runpy;h=runpy.run_path(sys.argv[2]);print(json.dumps(h["rpc"](__import__("pathlib").Path(sys.argv[3]),json.loads(sys.argv[4]))))'
        result=subprocess.run(['python3','-c',code,str(SCRIPT.parent),str(SCRIPT),str(self.data),json.dumps({'version':1,'action':'ping'})],capture_output=True,text=True,check=True)
        ping=json.loads(result.stdout);self.assertTrue(ping['childAlive']);self.assertEqual(ping['childPid'],first['pid']);self.assertEqual(ping['binding'],dict(version=1,workspaceId='task',generation=2,storageIncarnationId='disk',apiUrl='http://127.0.0.1'));self.assertEqual(set(ping['binding']),{'version','workspaceId','generation','storageIncarnationId','apiUrl'})
        self.assertEqual((self.checkout/'dirty').read_text(),'retained uncommitted work')
        self.assertNotIn('private-fixture-token',(self.data/'cloud-runtime-supervision.json').read_text())
    def test_fences_workspace_disk_generation_and_operation_reuse(self):
        request=self.request();helper.rpc(self.data,request);self.child()
        for key,value in [('workspaceId','other'),('generation',3),('storageIncarnationId','other-disk'),('apiUrl','http://localhost')]:
            changed=dict(request);changed[key]=value
            with self.assertRaises(helper.Rejected):helper.rpc(self.data,changed)
        changed=dict(request);changed['retained']=True;changed.pop('bootTokenFile')
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,changed)
    def test_retained_restart_preserves_identity_checkout_and_no_prompt_field(self):
        helper.rpc(self.data,self.request());first=self.child();self.stop()
        self.start();resumed=helper.rpc(self.data,self.request('op-resume',True))
        end=time.monotonic()+4
        while time.monotonic()<end:
            second=self.child()
            if second['pid']!=first['pid']:break
            time.sleep(.01)
        self.assertNotEqual(resumed['childPid'],first['pid']);self.assertEqual(second['retained'],'true')
        self.assertEqual((self.checkout/'dirty').read_text(),'retained uncommitted work')
        invalid=self.request('op-bad',True);invalid['prompt']='must never be replayed'
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,invalid)
    def wait_child(self,other,timeout=8):
        """The next runtime the supervisor starts after `other` (a pid)."""
        end=time.monotonic()+timeout
        while time.monotonic()<end:
            try:
                child=json.loads((self.data/'child.json').read_text())
                if child['pid']!=other:return child
            except (OSError,ValueError):pass
            time.sleep(.05)
        self.fail('runtime not relaunched')
    def test_a_killed_runtime_rejoins_with_its_stored_identity(self):
        # An agent's command (pkill, a test fixture) or the OOM killer takes the
        # runtime down: the server never relaunches an awake computer's runtime.
        helper.rpc(self.data,self.request());first=self.child()
        os.kill(first['pid'],signal.SIGKILL)
        second=self.wait_child(first['pid'])
        self.assertEqual(second['retained'],'true')
        ping=helper.rpc(self.data,{'version':1,'action':'ping'})
        self.assertEqual((ping['childAlive'],ping['childPid'],ping['relaunchVersion']),(True,second['pid'],1))
    def test_a_runtime_that_exits_on_its_own_stays_down(self):
        # Exit 0 is a requested shutdown (pause, repair, capture's SIGINT and
        # SIGTERM); any other status is the runtime refusing (fenced, revoked).
        helper.rpc(self.data,self.request());first=self.child()
        (self.data/'child.json').unlink();os.kill(first['pid'],signal.SIGTERM)
        time.sleep(2.5)
        self.assertFalse((self.data/'child.json').exists())
        helper.rpc(self.data,self.request('op-error',True));second=self.child()
        (self.data/'child.json').unlink();os.kill(second['pid'],signal.SIGUSR1)
        time.sleep(2.5)
        self.assertFalse((self.data/'child.json').exists())
        self.assertFalse(helper.rpc(self.data,{'version':1,'action':'ping'})['childAlive'])
        self.assertFalse((self.status/helper.RELAUNCH_MARKER).exists())
    def test_a_launch_leaves_the_runtime_ipc_directory_as_the_runtime_expects(self):
        # The runtime enrolls a new store only when .runtime-supervision holds
        # exactly these three entries (runtime_storage_boot_artifact_invalid
        # otherwise); the relaunch marker lives in the status directory.
        helper.rpc(self.data,self.request());self.child()
        self.assertEqual({p.name for p in (self.data/'.runtime-supervision').iterdir()},{'supervisor.lock','supervisor.json','control.sock'})
        self.assertTrue((self.status/helper.RELAUNCH_MARKER).exists())
    def test_a_killed_supervisor_restarted_in_the_same_boot_relaunches_its_runtime(self):
        # The 2026-12-16 incident: everything in the service died, systemd
        # restarted the supervisor, and nothing launched the runtime again.
        helper.rpc(self.data,self.request());first=self.child()
        self.server.kill();self.server.wait(timeout=5)
        os.kill(first['pid'],signal.SIGKILL)
        self.start();second=self.wait_child(first['pid'])
        self.assertEqual(second['retained'],'true')
    def test_a_supervisor_started_after_a_reboot_waits_for_the_server(self):
        helper.rpc(self.data,self.request());first=self.child()
        self.server.kill();self.server.wait(timeout=5);os.kill(first['pid'],signal.SIGKILL)
        marker=self.status/helper.RELAUNCH_MARKER
        value=json.loads(marker.read_text());value['bootId']='another-boot';marker.write_text(json.dumps(value))
        (self.data/'child.json').unlink();self.start();time.sleep(2)
        self.assertFalse((self.data/'child.json').exists());self.assertFalse(marker.exists())
    def test_a_signalled_supervisor_with_a_bound_runtime_asks_to_be_restarted(self):
        helper.rpc(self.data,self.request());self.child()
        self.server.terminate();self.assertEqual(self.server.wait(timeout=8),helper.SIGNALLED_EXIT)
    def test_memory_resume_wakes_same_child_and_is_idempotent(self):
        helper.rpc(self.data,self.request());first=self.child()
        request=self.request('op-memory-wake',True)
        one=helper.rpc(self.data,request);two=helper.rpc(self.data,request)
        self.assertEqual(one['childPid'],first['pid']);self.assertEqual(two['childPid'],first['pid'])
    def test_a_redelivered_wake_the_busy_core_cannot_answer_is_still_accepted(self):
        """REGRESSION GUARD (2026-12-22, ZUSE-302): the server re-delivers a
        resume while the core is still authorizing the wake it already took.
        Its wake socket exists but nobody answers; that re-delivery failed
        with runtime_supervisor_resume_unconfirmed and the server rolled the
        runtime back. The first ACK stands; a never-acknowledged wake does not."""
        helper.rpc(self.data,self.request());first=self.child()
        request=self.request('op-memory-wake',True)
        self.assertEqual(helper.rpc(self.data,request)['childPid'],first['pid'])
        memory=self.data/'.runtime-memory';memory.mkdir(mode=0o700)
        listener=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);self.addCleanup(listener.close)
        listener.bind(str(memory/'wake.sock'));os.chmod(memory/'wake.sock',0o600)
        self.binary.write_text('#!/bin/sh\nexit 1\n')
        self.assertEqual(helper.rpc(self.data,request)['childPid'],first['pid'])
        self.assertEqual(self.child()['pid'],first['pid'])
        with self.assertRaisesRegex(helper.Rejected,'runtime_supervisor_resume_unconfirmed'):
            helper.rpc(self.data,self.request('op-next-wake',True))
    def test_recovery_private_handoff_is_idempotent_cancellable_and_fenced(self):
        operation='restore-only';directory=self.recovery/operation;directory.mkdir(mode=0o700)
        config=dict(operationId=operation,workspaceId='task',mode='restore',home=str(self.data.parent),repositoriesPath=str(self.checkout),supervisorBinding=dict(workspaceId='task',generation=2,storageIncarnationId='disk'),token='never-in-ipc',key='never-in-receipts')
        path=directory/'config.json';path.write_text(json.dumps(config));path.chmod(0o600)
        request=dict(version=1,action='recover',operationId=operation)
        first=helper.rpc(self.data,request)
        binding=self.data/'cloud-runtime-supervisor-recovery.json';before=(binding.stat().st_ino,binding.stat().st_mtime_ns,self.data.stat().st_mtime_ns)
        second=helper.rpc(self.data,request)
        self.assertEqual(first['childPid'],second['childPid'])
        self.assertEqual(before,(binding.stat().st_ino,binding.stat().st_mtime_ns,self.data.stat().st_mtime_ns),'a repeated handoff must not rewrite the data directory under a capture')
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,self.request())
        helper.rpc(self.data,dict(version=1,action='cancel-recovery',operationId=operation))
        deadline=time.monotonic()+4
        while time.monotonic()<deadline:
            if not helper.rpc(self.data,{'version':1,'action':'ping'})['recoveryAlive']:break
            time.sleep(.02)
        self.assertFalse(helper.rpc(self.data,{'version':1,'action':'ping'})['recoveryAlive'])
        invalid=self.request();invalid['generation']=3
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,invalid)
        self.assertNotIn('never-in-',(self.data/'cloud-runtime-supervisor-recovery.json').read_text())

    def test_wrong_mode_file_and_symlink_are_rejected(self):
        request=self.request();Path(request['bootTokenFile']).chmod(0o644)
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,request)
        Path(request['bootTokenFile']).unlink();Path(request['bootTokenFile']).symlink_to(self.status/'not-a-token')
        with self.assertRaises(helper.Rejected):helper.rpc(self.data,request)

class ClientRefusalTest(unittest.TestCase):
    """A refused client call exits with one code line the server can log."""
    def test_refusals_name_their_code_and_never_a_traceback(self):
        self.assertEqual(helper.refusal(helper.Rejected('runtime_supervisor_runtime_not_quiesced')),'runtime_supervisor_runtime_not_quiesced')
        self.assertEqual(helper.refusal(helper.Rejected('supervisor_recovery_cancelled')),'supervisor_recovery_cancelled')
        self.assertEqual(helper.refusal(helper.Rejected('Not a code: /path')),'runtime_supervisor_handoff_failed')
        self.assertEqual(helper.refusal(ConnectionRefusedError()),'runtime_supervisor_handoff_failed')
        self.assertEqual(helper.refusal(KeyError('x')),'runtime_supervisor_client_failed')
        with tempfile.TemporaryDirectory(prefix='zuse-supervisor-client-') as directory:
            # No supervisor listening: the client names the failure.
            result=subprocess.run(['python3',str(SCRIPT),'--data-dir',directory,'--operation-id','op','recover'],capture_output=True,text=True,timeout=60)
            self.assertNotEqual(result.returncode,0)
            self.assertEqual(result.stderr.strip().splitlines()[-1],'runtime_supervisor_handoff_failed')

UPDATE_TESTS=Path(__file__).resolve().with_name('runtime-update.py')
update_spec=importlib.util.spec_from_file_location('runtime_update_tests',UPDATE_TESTS)
update_tests=importlib.util.module_from_spec(update_spec);update_spec.loader.exec_module(update_tests)
update_helper=update_tests.helper

@unittest.skipUnless(sys.platform=='linux','Linux guest peer credentials')
class UpdateWatchdogTest(unittest.TestCase):
    """A new runtime that dies before it proves healthy is rolled back by the
    supervisor (without its help) and the previous runtime relaunched once."""
    def setUp(self):
        self.temp=tempfile.TemporaryDirectory(prefix='zuse-watchdog-');self.addCleanup(self.temp.cleanup)
        self.root=Path(self.temp.name);os.chmod(self.root,0o755)
        self.data=self.root/'home'/'.zuse-data';self.data.mkdir(parents=True,mode=0o700);os.chmod(self.data.parent,0o755)
        self.updates=self.data/'runtime-updates';self.updates.mkdir(mode=0o700)
        self.status=self.root/'status';self.status.mkdir(mode=0o700);self.checkout=self.root/'repo';self.checkout.mkdir()
        self.state=self.root/'state';self.state.mkdir(mode=0o755)
        self.bin=self.root/'bin';self.bin.mkdir(mode=0o755);self.binary=self.bin/'zuse-cloud-runtime'
        self.old=update_tests.runtime_bytes('old');self.new=update_tests.runtime_bytes('new')
        self.binary.write_bytes(self.old);self.binary.chmod(0o755)
        self.recovery=self.root/'recovery';self.recovery.mkdir(mode=0o700)
        # A runtime that crashes at once when the new release is installed.
        self.launcher=self.root/'launch';self.launcher.write_text('''#!/usr/bin/env python3
import json,os,sys,time
from pathlib import Path
p=Path(os.environ['ZUSE_USER_DATA']);binary=Path(os.environ['ZUSE_RUNTIME_BINARY']).read_bytes()
with (p/'launches.jsonl').open('a') as out:out.write(json.dumps({'pid':os.getpid(),'retained':os.environ['ZUSE_RUNTIME_RETAINED'],'new':b'release new' in binary,'token':os.environ.get('ZUSE_RUNTIME_BOOT_TOKEN_FILE')})+'\\n')
(p/'cloud-runtime-identity.json').write_text('{}')
token=os.environ.get('ZUSE_RUNTIME_BOOT_TOKEN_FILE')
if token and os.path.exists(token):os.unlink(token)
if b'release new' in binary:sys.exit(1)
while True:time.sleep(.1)
''');self.launcher.chmod(0o700)
        self.server=None
    def serve(self,layout):
        self.server=subprocess.Popen(['python3',str(SCRIPT),'--data-dir',str(self.data),'--workspace-root',str(self.checkout),'--status-dir',str(self.status),
            '--launcher',str(self.launcher),'--binary',str(self.binary),'--recovery-root',str(self.recovery),'--recovery-launcher',str(self.root/'none'),
            '--update-state',str(self.state),'--update-helper',str(self.root/'none'),'--update-layout',layout,'serve'],
            stdout=subprocess.DEVNULL,stderr=subprocess.PIPE,start_new_session=True)
        def stop():
            if self.server.poll() is None:self.server.terminate();self.server.wait(timeout=8)
            self.server.stderr.close()
        self.addCleanup(stop)
        end=time.monotonic()+4
        while time.monotonic()<end:
            try:helper.rpc(self.data,{'version':1,'action':'ping'});return
            except (OSError,helper.Rejected):time.sleep(.01)
        self.fail('supervisor failed to start')
    def launch(self):
        token=self.status/'rust-boot-op-first';token.write_text('private-fixture-token');token.chmod(0o600)
        helper.rpc(self.data,dict(version=1,action='launch',operationId='op-first',workspaceId='task',generation=2,storageIncarnationId='disk',apiUrl='http://127.0.0.1',retained=False,bootTokenFile=str(token)))
    def launches(self):
        path=self.data/'launches.jsonl'
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []
    def wait_for(self,condition,timeout=8):
        end=time.monotonic()+timeout
        while time.monotonic()<end:
            if condition():return
            time.sleep(.05)
        self.fail('condition not reached')
    def alive_pid(self):
        ping=helper.rpc(self.data,{'version':1,'action':'ping'})
        return ping['childPid'] if ping['childAlive'] else None
    def assert_no_further_relaunch(self,count):
        time.sleep(2.5)
        self.assertEqual(len(self.launches()),count)
        self.assertIsNone(self.alive_pid())
    def helper_env(self):
        overrides=dict(DATA_DIR=self.updates,STATE_DIR=self.state,RUNTIME_ROOT=self.root/'opt-runtime',INSTALLED=self.binary,
            PUBLIC_KEY=self.root/'release.pub',OWNER_UID=os.getuid(),TASK_UID=os.getuid(),TASK_GID=os.getgid(),ARCHITECTURE='x86_64')
        saved={k:os.environ.get(k) for k in ('ZUSE_RUNTIME_UPDATE_'+n for n in overrides)}
        def restore():
            for k,v in saved.items():
                if v is None:os.environ.pop(k,None)
                else:os.environ[k]=v
        self.addCleanup(restore)
        for name,value in overrides.items():os.environ['ZUSE_RUNTIME_UPDATE_'+name]=str(value)
    def commit_with_helper(self):
        """The real root helper installs the new release (as after a `now` swap)."""
        old_umask=os.umask(0o022);self.addCleanup(os.umask,old_umask)
        keys=self.root/'keys';keys.mkdir();private=keys/'release.pem'
        update_tests.openssl('genpkey','-algorithm','ed25519','-out',str(private))
        public=update_tests.openssl('pkey','-in',str(private),'-pubout','-outform','DER')[-32:]
        (self.root/'release.pub').write_text(__import__('base64').b64encode(public).decode()+'\n');(self.root/'release.pub').chmod(0o644)
        (self.root/'opt-runtime'/'releases').mkdir(parents=True,mode=0o755)
        self.helper_env()
        digest=update_tests.sha(self.new)
        release={'sha256':digest,'version':'2.0.0','architecture':'x86_64','storageFormats':['zuse-rust-engine-v1']}
        message=keys/'message';message.write_bytes(update_helper.signing_bytes(release))
        signature=update_tests.openssl('pkeyutl','-sign','-inkey',str(private),'-rawin','-in',str(message))
        staged=self.updates/'staged'/digest;staged.mkdir(parents=True,mode=0o700)
        (staged/'zuse-cloud-runtime').write_bytes(self.new)
        (staged/'release.json').write_text(json.dumps({'release':release,'signature':__import__('base64').b64encode(signature).decode(),'updateId':'update-1'}))
        (self.updates/'request.json').write_text(json.dumps({'sha256':digest,'updateId':'update-1','requestedAt':1}))
        self.assertEqual(update_helper.main(['run']),0)
        self.assertEqual(json.loads((self.state/'result.json').read_text())['outcome'],'committed')
        self.assertEqual(self.binary.read_bytes(),self.new)
        return digest
    def run_helper_on_rollback(self):
        """Stands in for the helper's systemd path unit (PathExists=rollback.json)."""
        done=threading.Event();outcome={}
        def watch():
            end=time.monotonic()+10
            while time.monotonic()<end:
                if (self.updates/'rollback.json').exists():
                    outcome['request']=json.loads((self.updates/'rollback.json').read_text())
                    outcome['code']=update_helper.main(['run']);break
                time.sleep(.02)
            done.set()
        threading.Thread(target=watch,daemon=True).start()
        return done,outcome

    def test_root_crash_in_probation_rolls_back_through_the_helper_and_relaunches_once(self):
        digest=self.commit_with_helper();self.serve('root')
        done,outcome=self.run_helper_on_rollback()
        self.launch()
        self.assertTrue(done.wait(10));self.assertEqual(outcome['code'],0)
        self.assertEqual(outcome['request'],{'updateId':'update-1','sha256':digest})
        result=json.loads((self.state/'result.json').read_text())
        self.assertEqual((result['outcome'],result['updateId']),('rolled-back','update-1'))
        self.assertEqual(self.binary.read_bytes(),self.old)
        self.wait_for(lambda:len(self.launches())==2 and self.alive_pid())
        first,second=self.launches()
        self.assertEqual((first['new'],second['new']),(True,False))
        # The failed start consumed the boot credential: the relaunch resumes the stored identity.
        self.assertEqual((second['retained'],second['token']),('true',None))
        self.assertEqual(self.alive_pid(),second['pid'])
        record=json.loads((self.data/'cloud-runtime-supervisor-update-rollbacks.json').read_text())['update-1']
        self.assertEqual((record['phase'],record['layout'],record['exitCode']),('relaunched','root',1))
        # The restored runtime also dying is relaunched like any killed runtime,
        # without another rollback.
        os.kill(second['pid'],signal.SIGKILL)
        self.wait_for(lambda:len(self.launches())==3 and self.alive_pid())
        third=self.launches()[2]
        self.assertEqual((third['new'],third['retained'],third['token']),(False,'true',None))
        self.assertFalse((self.updates/'rollback.json').exists())

class RelaunchBoundsTest(unittest.TestCase):
    """A runtime that keeps dying (fenced, broken) is left to the server."""
    def test_relaunches_are_bounded_and_wait_for_repairs_and_rollbacks(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);data=root/'data'
            supervisor=helper.Supervisor(data,root/'repo',root/'status',root/'launch',root/'runtime',root/'recovery',root/'none',root/'state',root/'none','root')
            supervisor.repair_module=type('Repair',(),{'retire_owned':staticmethod(lambda pid:0)})
            supervisor.record=dict(version=1,identity=dict(version=1,workspaceId='task',generation=2,storageIncarnationId='disk',apiUrl='http://127.0.0.1'),receipts={'op-first':'x'})
            (data/'cloud-runtime-identity.json').write_text('{}')
            spawned=[]
            class Dead:
                returncode=-9
                pid=1
                def poll(self):return self.returncode
            def spawn(env):spawned.append(env);supervisor.child=Dead()
            supervisor.spawn=spawn;supervisor.child=Dead()
            saved=helper.RELAUNCH_DELAYS;helper.RELAUNCH_DELAYS=(0,0,0)
            try:
                for _ in range(10):supervisor.watch_runtime()
            finally:helper.RELAUNCH_DELAYS=saved
            self.assertEqual(len(spawned),3)
            self.assertEqual({(e['ZUSE_RUNTIME_RETAINED'],e['ZUSE_RUNTIME_OPERATION_ID'],e['ZUSE_RUNTIME_GENERATION']) for e in spawned},{('true','op-first','2')})
            self.assertTrue(all('ZUSE_RUNTIME_BOOT_TOKEN_FILE' not in e for e in spawned))
            supervisor.relaunches=[];supervisor.child=Dead()
            supervisor.repairs={'repair-1':{'phase':'stopping'}}
            self.assertEqual(supervisor.relaunch_blocked(),'repair')
            supervisor.repairs={};supervisor.update_owned=supervisor.child
            self.assertEqual(supervisor.relaunch_blocked(),'update-rollback')
            supervisor.update_owned=None;supervisor.record=None
            self.assertEqual(supervisor.relaunch_blocked(),'unbound')

class AgentWarmupTest(unittest.TestCase):
    def test_boot_reads_only_the_recorded_agent_inside_harness_releases(self):
        with tempfile.TemporaryDirectory() as directory:
            root=Path(directory);releases=root/'releases';agent=releases/'release-1'/'codex'
            agent.parent.mkdir(parents=True);agent.write_bytes(b'x'*(3<<20))
            data=root/'data';data.mkdir()
            self.assertIsNone(helper.warm_agent(data,releases),'no record yet: nothing to read')
            (data/helper.AGENT_RECORD).write_text(str(agent))
            reader=helper.warm_agent(data,releases);self.assertIsNotNone(reader)
            self.assertEqual(reader.wait(5),0,'a separate reader process reads it through')
            outside=root/'elsewhere';outside.write_bytes(b'secret')
            (data/helper.AGENT_RECORD).write_text(str(outside))
            self.assertIsNone(helper.warm_agent(data,releases),'paths outside harness releases are ignored')
            (data/helper.AGENT_RECORD).write_text(str(agent.parent))
            self.assertIsNone(helper.warm_agent(data,releases),'directories are ignored')
            link=releases/'release-1'/'link';link.symlink_to(outside)
            (data/helper.AGENT_RECORD).write_text(str(link))
            self.assertIsNone(helper.warm_agent(data,releases),'symlinks leaving releases are ignored')
            record=data/helper.AGENT_RECORD;record.unlink();os.mkfifo(record)
            started=time.monotonic()
            self.assertIsNone(helper.warm_agent(data,releases),'a FIFO record is ignored without blocking')
            self.assertLess(time.monotonic()-started,1)
            record.unlink();record.symlink_to(data/'elsewhere-record')
            self.assertIsNone(helper.warm_agent(data,releases),'a linked record is not followed')
            record.unlink();record.write_text(str(agent)+' '*5000)
            self.assertIsNone(helper.warm_agent(data,releases),'an oversized record is ignored')
            (releases/'loop-a').symlink_to(releases/'loop-b');(releases/'loop-b').symlink_to(releases/'loop-a')
            record.write_text(str(releases/'loop-a'))
            self.assertIsNone(helper.warm_agent(data,releases),'a symlink loop is ignored')

if __name__=='__main__':unittest.main()
