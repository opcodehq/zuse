#!/usr/bin/env python3
"""Resident, account-free boot owner and bounded private runtime handoff.

The resident process is the provider's boot command, never a one-shot exec child.
Only workspace/generation/disk metadata and an existing private token FILE path
cross IPC; prompts and credential values never enter launch requests or receipts.
"""
import argparse
import ctypes
import errno
import fcntl
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import pwd
import re
import signal
import socket
import stat
import struct
import subprocess
import sys
import time
import urllib.parse
import uuid

VERSION=1
LIMIT=65536
SAFE=re.compile(r'[A-Za-z0-9_.:-]{1,160}\Z')
INHERIT=('PATH','HOME','USER','LOGNAME','LANG','LC_ALL','SHELL','TMPDIR',
         'ZUSE_HARNESS_ROOT','ZUSE_HARNESS_CHANNEL','ZUSE_RUNTIME_BINARY',
         # Home-directory layouts (no root, e.g. Prized) relocate these tools.
         'ZUSE_HARNESS_RELEASE_TOOL','ZUSE_RUNTIME_SUPERVISOR')
FIELDS={'version','action','operationId','workspaceId','generation','storageIncarnationId','apiUrl','bootTokenFile','retained'}

class Rejected(Exception):pass

# In-place runtime updates (internal-docs/cloud-runtime-updates.md). The new
# runtime owns its probation, but one that crashes before its own update code
# runs cannot roll itself back: the watchdog below does it without its help.
UPDATE_STATE=Path('/var/lib/zuse/runtime-update')
UPDATE_HELPER=Path('/usr/local/libexec/zuse/runtime-update.py')
UPDATE_ROLLBACK_WAIT=60
SHA256=re.compile(r'[a-f0-9]{64}\Z')

# A bound runtime that dies without being asked to (killed by an agent's
# command, the kernel's OOM killer, a crash), or whose supervisor systemd
# restarted, rejoins at once with its stored identity. The server never
# relaunches the runtime of an awake computer, so before this it stayed gone
# until the lost-runtime backstop slept the computer (2026-12-16). Bounded:
# a runtime that keeps dying (fenced, broken) is left to the server.
RELAUNCH_DELAYS=(1,5,15)
RELAUNCH_WINDOW=600
# Kept in the status directory with the runtime log and boot token, never in
# the data directory or its .runtime-supervision IPC directory: the runtime
# accepts only its exact known entries there when it enrolls a new store, and
# any extra file fails the start with runtime_storage_boot_artifact_invalid.
RELAUNCH_MARKER='.runtime-relaunch.json'
RUST_PANIC=101
BOOT_ID=Path('/proc/sys/kernel/random/boot_id')
# Exit status of a supervisor ended by a signal while a runtime was bound: the
# unit restarts it (RestartForceExitStatus) unless systemd itself stopped it.
SIGNALLED_EXIT=75

def boot_id(path=BOOT_ID):
    try:return path.read_text().strip() or None
    except OSError:return None

def log(event,**fields):print(json.dumps(dict(event=event,**fields)),file=sys.stderr,flush=True)

def require(value,code):
    if not value:raise Rejected(code)

def canonical(value):return json.dumps(value,sort_keys=True,separators=(',',':')).encode()

def atomic(path,value):
    temporary=path.parent/('.runtime-write-supervisor-'+uuid.uuid4().hex)
    fd=os.open(temporary,os.O_WRONLY|os.O_CREAT|os.O_EXCL|os.O_CLOEXEC,0o600)
    try:
        with os.fdopen(fd,'wb') as output:output.write(canonical(value)+b'\n');output.flush();os.fsync(output.fileno())
        os.replace(temporary,path)
        directory=os.open(path.parent,os.O_DIRECTORY|os.O_CLOEXEC)
        try:os.fsync(directory)
        finally:os.close(directory)
    finally:temporary.unlink(missing_ok=True)

def private_directory(path):
    require(path.is_absolute(),'supervisor_directory_invalid')
    for parent in path.parents:
        if parent.exists():require(not parent.is_symlink(),'supervisor_directory_symlink')
    path.mkdir(mode=0o700,parents=True,exist_ok=True)
    info=path.lstat();require(stat.S_ISDIR(info.st_mode) and info.st_uid==os.getuid(),'supervisor_directory_owner')
    require(stat.S_IMODE(info.st_mode)&0o077==0,'supervisor_directory_not_private')

def load_private(path):
    fd=os.open(path,os.O_RDONLY|os.O_CLOEXEC|os.O_NOFOLLOW)
    try:
        info=os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and info.st_uid==os.getuid() and not info.st_mode&0o077 and info.st_size<=LIMIT,'supervisor_private_file_invalid')
        with os.fdopen(fd,'rb',closefd=False) as source:return json.load(source)
    finally:os.close(fd)

def read_json(path,owner=None):
    """A small regular JSON file (never a link or FIFO), or None when absent."""
    try:fd=os.open(path,os.O_RDONLY|os.O_CLOEXEC|os.O_NOFOLLOW|os.O_NONBLOCK)
    except FileNotFoundError:return None
    try:
        info=os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_size>LIMIT or (owner is not None and info.st_uid!=owner):return None
        with os.fdopen(fd,'rb',closefd=False) as source:return json.loads(source.read(LIMIT+1))
    finally:os.close(fd)

def file_sha256(path):
    digest=hashlib.sha256()
    with open(path,'rb') as source:
        while block:=source.read(1048576):digest.update(block)
    return digest.hexdigest()

def text(value,code):
    require(isinstance(value,str) and 0<len(value)<=512 and all(ord(c)>=32 for c in value),code)
    return value

def validated(request,status_root):
    require(isinstance(request,dict) and not(set(request)-FIELDS) and request.get('version')==VERSION,'supervisor_request_invalid')
    require(request.get('action')=='launch','supervisor_action_invalid')
    operation=request.get('operationId');require(isinstance(operation,str) and SAFE.fullmatch(operation),'supervisor_operation_invalid')
    generation=request.get('generation');require(type(generation) is int and 1<=generation<=2**63-1,'supervisor_generation_invalid')
    require(type(request.get('retained')) is bool,'supervisor_mode_invalid')
    workspace=text(request.get('workspaceId'),'supervisor_workspace_invalid')
    disk=text(request.get('storageIncarnationId'),'supervisor_disk_invalid')
    api=text(request.get('apiUrl'),'supervisor_api_invalid').rstrip('/')
    parsed=urllib.parse.urlsplit(api)
    require(parsed.scheme=='https' or (parsed.scheme=='http' and parsed.hostname in ('127.0.0.1','localhost','::1')),'supervisor_api_invalid')
    require(parsed.hostname and not parsed.username and not parsed.password and not parsed.query and not parsed.fragment,'supervisor_api_invalid')
    token=request.get('bootTokenFile')
    if request['retained']:require(token is None,'supervisor_retained_token_rejected')
    else:
        require(token==str(status_root/('rust-boot-'+operation)),'supervisor_boot_path_invalid')

    return dict(version=VERSION,workspaceId=workspace,generation=generation,storageIncarnationId=disk,apiUrl=api),operation

def child_session(parent):
    # Keep the child in this resident namespace, but not in a transient caller's
    # process group. If the supervisor dies, its child must not become an orphan.
    os.setsid()
    libc=ctypes.CDLL(None)
    libc.prctl(1,signal.SIGTERM,0,0,0)
    if os.getppid()!=parent:os.kill(os.getpid(),signal.SIGTERM)

class Supervisor:
    def __init__(self,data,checkout,status_root,launcher,binary,recovery_root=None,recovery_launcher=None,update_state=UPDATE_STATE,update_helper=UPDATE_HELPER,update_layout='auto'):
        self.data=data;self.checkout=checkout;self.status_root=status_root;self.launcher=launcher;self.binary=binary
        self.update_state=update_state;self.update_helper=update_helper;self.update_layout=update_layout
        # Last launch environment (relaunched once, only to recover from a failed
        # update), the child exit already judged, and a pending root rollback.
        self.launch_env=None;self.observed=None;self.rollback_wait=None
        private_directory(data)
        self.ipc=data/'.runtime-supervision';private_directory(self.ipc)
        self.identity_path=data/'cloud-runtime-supervision.json'
        self.record=load_private(self.identity_path) if self.identity_path.exists() else None
        self.recovery_binding_path=data/'cloud-runtime-supervisor-recovery.json'
        self.recovery_binding=load_private(self.recovery_binding_path) if self.recovery_binding_path.exists() else None
        self.recovery_root=recovery_root or Path('/var/lib/zuse/recovery')
        self.recovery_launcher=recovery_launcher or Path('/usr/local/lib/zuse/launch-rust-recovery')
        self.child=None;self.recoveries={};self.cancelled={};self.nonce=uuid.uuid4().hex;self.stopping=False
        self.repair_module=None;self.repair_launch=False
        # Crash relaunch: (child it replaces, monotonic due time), past relaunch
        # times, the exited child already judged, and the child a failed
        # update's rollback took over.
        self.relaunch_due=None;self.relaunches=[];self.relaunch_judged=None;self.update_owned=None;self.signalled=False
        module_path=Path(__file__).with_name('runtime-repair.py')
        if module_path.is_file() and not module_path.is_symlink():
            spec=importlib.util.spec_from_file_location('zuse_runtime_repair',module_path)
            module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
            if module.enable_subreaper():self.repair_module=module
        self.recreation_module=None
        module_path=Path(__file__).with_name('runtime-recreation.py')
        if module_path.is_file() and not module_path.is_symlink():
            spec=importlib.util.spec_from_file_location('zuse_runtime_recreation',module_path)
            module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
            self.recreation_module=module
        self.repairs_path=data/'cloud-runtime-supervisor-repairs.json'
        self.repairs=load_private(self.repairs_path) if self.repairs_path.exists() else {}
        self.rollbacks_path=data/'cloud-runtime-supervisor-update-rollbacks.json'
        self.rollbacks=load_private(self.rollbacks_path) if self.rollbacks_path.exists() else {}
        self.socket_path=self.ipc/'control.sock'
        self.relaunch_marker=status_root/RELAUNCH_MARKER
        self.base_env={key:value for key,value in os.environ.items() if key in INHERIT}
        self.base_env.update(HOME=str(data.parent),USER=pwd.getpwuid(os.getuid()).pw_name,
            ZUSE_USER_DATA=str(data),ZUSE_CLOUD_WORKSPACE_ROOT=str(checkout),
            ZUSE_WORKSPACE_RUNTIME_STATUS_DIR=str(status_root),ZUSE_RUNTIME_BINARY=str(binary))
    def reap(self):
        while True:
            try:pid,status=os.waitpid(-1,os.WNOHANG)
            except ChildProcessError:return
            if not pid:return
            if self.child and self.child.pid==pid:self.child.returncode=os.waitstatus_to_exitcode(status)
            for child in self.recoveries.values():
                if child.pid==pid:child.returncode=os.waitstatus_to_exitcode(status)
    def alive(self):return self.child is not None and self.child.poll() is None
    def ping(self):
        self.reap()
        return dict(version=VERSION,publicationStopVersion=1,relaunchVersion=1,repairVersion=1 if self.repair_module else None,recreationVersion=1 if self.recreation_module else None,bootNonce=self.nonce,residentPid=os.getpid(),bound=self.record is not None,**({'binding':{k:self.record['identity'].get(k) for k in ('version','workspaceId','generation','storageIncarnationId','apiUrl')}} if self.record else {}),childAlive=self.alive(),recoveryAlive=any(child.poll() is None for child in self.recoveries.values()),childPid=self.child.pid if self.alive() else None)
    def publication_stop(self,request):
        # Only clean, credential-free builders may end this resident. This is
        # deliberately separate from retained-task pause/repair/recovery.
        require(isinstance(request,dict) and set(request)=={'version','action','operationId','expectedBootNonce'} and request['version']==VERSION,'publication_stop_frame_invalid')
        require(isinstance(request['operationId'],str) and SAFE.fullmatch(request['operationId']) and request['expectedBootNonce']==self.nonce,'publication_stop_identity_mismatch')
        self.reap()
        require(self.record is None and self.recovery_binding is None and not self.repairs and not self.alive() and not any(child.poll() is None for child in self.recoveries.values()) and not self.cancelled,'publication_stop_runtime_bound')
        require(os.getpid()!=1,'publication_stop_primary_owner_unsupported')
        self.relaunch_marker.unlink(missing_ok=True)
        for root in (self.checkout,self.status_root,self.recovery_root):
            require(root.is_dir() and not root.is_symlink() and not any(root.iterdir()),'publication_stop_runtime_data_present')
        require(set(path.name for path in self.data.iterdir())=={'.runtime-supervision'},'publication_stop_runtime_data_present')
        require(not Path('/proc/self/task/'+str(os.getpid())+'/children').read_text().split(),'publication_stop_live_descendants')
        require(set(path.name for path in self.ipc.iterdir())=={'supervisor.lock','supervisor.json','control.sock'},'publication_stop_unknown_ipc')
        for name,socket_file in [('supervisor.lock',False),('supervisor.json',False),('control.sock',True)]:
            meta=(self.ipc/name).lstat()
            require(meta.st_uid==os.getuid() and meta.st_nlink==1 and stat.S_IMODE(meta.st_mode)==0o600 and (stat.S_ISSOCK(meta.st_mode) if socket_file else stat.S_ISREG(meta.st_mode) and meta.st_nlink==1),'publication_stop_ipc_owner_invalid')
        saved=load_private(self.ipc/'supervisor.json')
        require(set(saved)=={'version','bootNonce','residentPid'} and saved.get('version')==VERSION and saved.get('residentPid')==os.getpid() and saved.get('bootNonce')==self.nonce,'publication_stop_resident_record_mismatch')
        self.stopping=True
        return dict(version=VERSION,action='publication-stop',operationId=request['operationId'],residentPid=os.getpid(),bootNonce=self.nonce,state='idle-stopping')
    def launch(self,request):
        self.reap()
        require(self.repair_launch or not any(r.get('phase')!='ready' for r in self.repairs.values()),'runtime_supervisor_repair_in_progress')
        require(not any(child.poll() is None for child in self.recoveries.values()),'runtime_supervisor_recovery_busy')
        require(self.rollback_wait is None,'runtime_supervisor_update_rollback_in_progress')
        identity,operation=validated(request,self.status_root)
        if self.record:require(self.record['identity']==identity,'runtime_supervisor_fenced')
        if self.recovery_binding:require(all(identity.get(key)==value for key,value in self.recovery_binding.items()),'runtime_supervisor_recovery_fenced')
        fingerprint=hashlib.sha256(canonical(request)).hexdigest()
        receipts=self.record.get('receipts',{}) if self.record else {}
        if operation in receipts:require(receipts[operation]==fingerprint,'runtime_supervisor_operation_conflict')
        if self.alive() and operation in receipts:
            # A local ACK confirms delivery, not successful remote authority or
            # grants. Re-deliver this same durable operation only while the
            # owned core is still parked; active children remain idempotent.
            parked=False
            if request['retained']:
                memory=self.data/'.runtime-memory';wake=memory/'wake.sock'
                if os.path.lexists(wake):
                    directory=memory.lstat();meta=wake.lstat()
                    require(stat.S_ISDIR(directory.st_mode) and directory.st_uid==os.getuid() and not directory.st_mode&0o077,'runtime_supervisor_memory_directory_invalid')
                    require(stat.S_ISSOCK(meta.st_mode) and meta.st_uid==os.getuid() and meta.st_nlink==1 and not meta.st_mode&0o077,'runtime_supervisor_memory_socket_invalid')
                    parked=True
            if not parked:return dict(version=VERSION,status='accepted',operationId=operation,childPid=self.child.pid)
        if self.alive():
            # A memory-preserving resume wakes the same core. The guest's own
            # signed lifecycle protocol remains the authority to reopen execution.
            if request['retained']:
                try:
                    code=subprocess.run([str(self.binary),'--workspace-id',identity['workspaceId'],
                        '--generation',str(identity['generation']),'--storage-incarnation-id',identity['storageIncarnationId'],
                        '--data-dir',str(self.data),'notify-resume','--operation-id',operation],
                        env=self.base_env,stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,timeout=8).returncode
                except subprocess.TimeoutExpired:code=None
                if code!=0:
                    # A re-delivery of an operation this core already
                    # acknowledged: the core took the first wake and is busy
                    # authorizing it, so its wake socket still exists but no
                    # longer answers (2026-12-22, ZUSE-302). The first ACK
                    # stands; the server's lifecycle decides readiness.
                    require(operation in receipts,'runtime_supervisor_resume_unconfirmed')
                    log('runtime_resume_redelivery_unconfirmed',operationId=operation,exitCode=code)
            else:require(operation in receipts,'runtime_supervisor_runtime_busy')
        else:
            # A dead Rust parent does not imply its setsid/native/tool children
            # stopped. Fence every owned descendant before reopening its WAL.
            # Live-child/idempotent and memory-resume paths above never retire it.
            if self.record is not None or self.child is not None:
                require(self.repair_module is not None,'runtime_supervisor_cold_recovery_unavailable')
                self.repair_module.retire_owned(os.getpid())
            # Persist original intent before spawning. A repeated delivery never
            # supplies/replays a prompt. The Rust journal owns command recovery.
            retained=request['retained'] or (self.data/'cloud-runtime-identity.json').is_file()
            if retained:require((self.data/'cloud-runtime-identity.json').is_file(),'supervisor_retained_identity_missing')
            else:
                info=Path(request['bootTokenFile']).lstat()
                require(stat.S_ISREG(info.st_mode) and info.st_uid==os.getuid() and not info.st_mode&0o077,'supervisor_boot_file_invalid')
            receipts[operation]=fingerprint
            self.record=dict(version=VERSION,identity=identity,receipts=dict(list(receipts.items())[-32:]))
            atomic(self.identity_path,self.record)
            env=dict(self.base_env,ZUSE_CLOUD_WORKSPACE_ID=identity['workspaceId'],ZUSE_API_URL=identity['apiUrl'],
                ZUSE_RUNTIME_GENERATION=str(identity['generation']),ZUSE_STORAGE_INCARNATION_ID=identity['storageIncarnationId'],
                ZUSE_RUNTIME_OPERATION_ID=operation,ZUSE_RUNTIME_RETAINED='true' if retained else 'false')
            if not retained:env['ZUSE_RUNTIME_BOOT_TOKEN_FILE']=request['bootTokenFile']
            self.spawn(env)
        receipts[operation]=fingerprint
        self.record=dict(version=VERSION,identity=identity,receipts=dict(list(receipts.items())[-32:]))
        atomic(self.identity_path,self.record)
        return dict(version=VERSION,status='accepted',operationId=operation,childPid=self.child.pid)
    def spawn(self,env):
        self.status_root.mkdir(mode=0o700,parents=True,exist_ok=True)
        log=os.open(self.status_root/'rust-runtime.log',os.O_WRONLY|os.O_APPEND|os.O_CREAT|os.O_CLOEXEC|os.O_NOFOLLOW,0o600)
        parent=os.getpid()
        try:self.child=subprocess.Popen([str(self.launcher),'--foreground'],env=env,stdin=subprocess.DEVNULL,stdout=log,stderr=log,preexec_fn=lambda:child_session(parent),close_fds=True)
        finally:os.close(log)
        self.launch_env=dict(env)
        # Same boot only: after a reboot or restore the server's resume owns the
        # launch. Best effort; without it a restarted supervisor waits as before.
        boot=boot_id()
        if boot:
            try:atomic(self.relaunch_marker,dict(version=VERSION,bootId=boot,operationId=env.get('ZUSE_RUNTIME_OPERATION_ID')))
            except OSError:pass
    # ------------------------------------------------------------ crash relaunch
    def relaunch_blocked(self):
        """Why a dead bound runtime must stay down for now, or None."""
        if self.stopping:return 'stopping'
        if self.record is None:return 'unbound'
        if self.alive():return 'alive'
        if self.rollback_wait is not None or (self.child is not None and self.child is self.update_owned):return 'update-rollback'
        if any(r.get('phase')!='ready' for r in self.repairs.values()):return 'repair'
        if any(child.poll() is None for child in self.recoveries.values()) or self.cancelled:return 'recovery'
        if not (self.data/'cloud-runtime-identity.json').is_file():return 'identity-missing'
        if self.repair_module is None:return 'retirement-unavailable'
        return None
    def watch_runtime(self):
        """Relaunch a bound runtime that was killed (a signal it does not
        handle: SIGKILL from an agent's command or the OOM killer, a crash) or
        panicked. It never exits that way when asked to stop: exit 0 is a
        requested shutdown (pause, repair, capture) and any other status is
        the runtime's own refusal (fenced, revoked), which the server owns."""
        child=self.child
        if self.relaunch_due is None:
            if child is None or child.returncode is None or child is self.relaunch_judged:return
            self.relaunch_judged=child
            if not(child.returncode<0 or child.returncode==RUST_PANIC):
                self.relaunch_marker.unlink(missing_ok=True);return
            self.schedule_relaunch('runtime-killed',exitCode=child.returncode)
            return
        pending,due=self.relaunch_due
        if pending is not self.child:self.relaunch_due=None;return
        if time.monotonic()<due:return
        self.relaunch_due=None
        blocked=self.relaunch_blocked()
        if blocked:return log('runtime_relaunch_skipped',reason=blocked)
        self.relaunches.append(time.monotonic())
        try:self.repair_module.retire_owned(os.getpid())
        except Exception as error:return log('runtime_relaunch_failed',error=type(error).__name__)
        identity=self.record['identity']
        env=dict(self.launch_env or self.base_env,ZUSE_CLOUD_WORKSPACE_ID=identity['workspaceId'],ZUSE_API_URL=identity['apiUrl'],
            ZUSE_RUNTIME_GENERATION=str(identity['generation']),ZUSE_STORAGE_INCARNATION_ID=identity['storageIncarnationId'],ZUSE_RUNTIME_RETAINED='true')
        # The stored identity is the credential; a boot token was consumed by the first start.
        env.pop('ZUSE_RUNTIME_BOOT_TOKEN_FILE',None)
        if 'ZUSE_RUNTIME_OPERATION_ID' not in env and self.record.get('receipts'):env['ZUSE_RUNTIME_OPERATION_ID']=list(self.record['receipts'])[-1]
        self.spawn(env);self.relaunch_judged=None
        log('runtime_relaunched',childPid=self.child.pid,attempt=len(self.relaunches))
    def schedule_relaunch(self,reason,**fields):
        blocked=self.relaunch_blocked()
        if blocked:return log('runtime_relaunch_skipped',reason=blocked,cause=reason,**fields)
        now=time.monotonic();self.relaunches=[t for t in self.relaunches if now-t<RELAUNCH_WINDOW]
        if len(self.relaunches)>=len(RELAUNCH_DELAYS):return log('runtime_relaunch_exhausted',cause=reason,attempts=len(self.relaunches),**fields)
        self.relaunch_due=(self.child,now+RELAUNCH_DELAYS[len(self.relaunches)])
        log('runtime_relaunch_scheduled',cause=reason,delay=RELAUNCH_DELAYS[len(self.relaunches)],**fields)
    def resume_after_restart(self):
        """systemd restarted this supervisor during the boot its runtime was
        launched in (the old one was killed): bring that runtime back."""
        marker=read_json(self.relaunch_marker,owner=os.getuid())
        if not isinstance(marker,dict) or marker.get('version')!=VERSION:return
        boot=boot_id()
        if not boot or marker.get('bootId')!=boot:
            self.relaunch_marker.unlink(missing_ok=True);return
        self.schedule_relaunch('supervisor-restarted')
        if self.relaunch_due:self.relaunch_due=(self.child,time.monotonic())
    # ------------------------------------------------------------ update watchdog
    def owned_layout(self):
        """Same rule as the runtime: an owned binary in a writable directory swaps
        itself (Prized); otherwise the root helper does (root bases)."""
        if self.update_layout!='auto':return self.update_layout=='owned'
        try:meta=self.binary.lstat()
        except OSError:return False
        return stat.S_ISREG(meta.st_mode) and meta.st_uid==os.geteuid() and os.access(self.binary.parent,os.W_OK|os.X_OK)
    def update_probation(self):
        """The update whose new runtime has not yet proved healthy, or None."""
        if self.owned_layout():
            journal=self.binary.parent.parent/'runtime-update'
            entry=read_json(journal/'journal.json',owner=os.getuid())
            if (isinstance(entry,dict) and entry.get('version')==1 and entry.get('phase') in ('swapped','probation')
                    and isinstance(entry.get('updateId'),str) and SAFE.fullmatch(entry['updateId'])
                    and all(isinstance(entry.get(k),str) and SHA256.fullmatch(entry[k]) for k in ('sha256','previousSha256'))):
                return dict(layout='owned',journal=journal,entry=entry,updateId=entry['updateId'],sha256=entry['sha256'])
            return None
        if self.update_layout=='auto' and not self.update_helper.is_file():return None
        # Root-owned and world-readable; the helper's journal next to it is root-only.
        result=read_json(self.update_state/'result.json')
        if not(isinstance(result,dict) and result.get('outcome')=='committed'
                and isinstance(result.get('updateId'),str) and SAFE.fullmatch(result['updateId'])
                and isinstance(result.get('sha256'),str) and SHA256.fullmatch(result['sha256'])):return None
        healthy=read_json(self.data/'runtime-updates'/'healthy.json',owner=os.getuid())
        if isinstance(healthy,dict) and healthy.get('sha256')==result['sha256'] and healthy.get('updateId')==result['updateId']:return None
        return dict(layout='root',updateId=result['updateId'],sha256=result['sha256'])
    def watch_update(self):
        """Roll back an update whose new runtime died before it proved healthy,
        then relaunch the previous runtime ONCE. A killed runtime outside an
        update is relaunched by watch_runtime."""
        if self.rollback_wait:return self.finish_rollback()
        child=self.child
        if child is None or child.returncode is None or child is self.observed:return
        self.observed=child
        # Exit 0 is a requested shutdown (pause, repair, SIGTERM); the runtime's
        # own probation decides at its next start.
        if child.returncode==0 or self.stopping or any(r.get('phase')!='ready' for r in self.repairs.values()):return
        try:probation=self.update_probation()
        except (OSError,ValueError):return
        # One rollback (and one relaunch) per update: a restored runtime that
        # also dies is left to normal recovery.
        if probation is None or probation['updateId'] in self.rollbacks:return
        update=probation['updateId']
        self.update_owned=child
        self.rollbacks[update]=dict(sha256=probation['sha256'],layout=probation['layout'],exitCode=child.returncode,phase='rolling-back',at=int(time.time()))
        self.rollbacks=dict(list(self.rollbacks.items())[-8:]);atomic(self.rollbacks_path,self.rollbacks)
        print(json.dumps(dict(event='runtime_update_watchdog_rollback',updateId=update,exitCode=child.returncode)),file=sys.stderr,flush=True)
        if probation['layout']=='owned':
            try:self.restore_owned(probation['journal'],probation['entry'])
            except (OSError,Rejected) as error:return self.rollback_done(update,'failed:'+str(error))
            return self.rollback_done(update,'rolled-back')
        updates=self.data/'runtime-updates';updates.mkdir(mode=0o700,exist_ok=True)
        # The root helper's path unit runs on rollback.json and restores `previous`.
        atomic(updates/'rollback.json',dict(updateId=update,sha256=probation['sha256']))
        self.rollback_wait=dict(updateId=update,deadline=time.monotonic()+UPDATE_ROLLBACK_WAIT)
    def finish_rollback(self):
        update=self.rollback_wait['updateId']
        try:result=read_json(self.update_state/'result.json')
        except (OSError,ValueError):result=None
        if isinstance(result,dict) and result.get('updateId')==update and result.get('outcome') in ('rolled-back','failed'):
            self.rollback_wait=None;return self.rollback_done(update,result['outcome'])
        if time.monotonic()>self.rollback_wait['deadline']:
            self.rollback_wait=None;return self.rollback_done(update,'unconfirmed')
    def rollback_done(self,update,outcome):
        record=self.rollbacks[update];record['phase']=outcome
        if outcome=='rolled-back' and self.launch_env is not None and not self.alive():
            if self.repair_module is not None:self.repair_module.retire_owned(os.getpid())
            env=dict(self.launch_env)
            # The failed start consumed any boot credential: resume the stored identity.
            if (self.data/'cloud-runtime-identity.json').is_file():
                env['ZUSE_RUNTIME_RETAINED']='true';env.pop('ZUSE_RUNTIME_BOOT_TOKEN_FILE',None)
            self.spawn(env);self.observed=None;self.relaunch_judged=None;record.update(phase='relaunched',childPid=self.child.pid)
        atomic(self.rollbacks_path,self.rollbacks)
    def restore_owned(self,journal,entry):
        """Prized: put `previous` back over the binary (same user) and journal it."""
        previous=entry['previousSha256']
        require(file_sha256(journal/'previous')==previous,'runtime_update_previous_mismatch')
        try:current=file_sha256(self.binary)
        except OSError:current=None
        if current!=previous:
            temporary=self.binary.parent/('.zuse-cloud-runtime.rollback-'+uuid.uuid4().hex)
            try:
                with open(journal/'previous','rb') as source,open(temporary,'xb') as output:
                    while block:=source.read(1048576):output.write(block)
                    output.flush();os.fchmod(output.fileno(),0o755);os.fsync(output.fileno())
                require(file_sha256(temporary)==previous,'runtime_update_previous_mismatch')
                os.replace(temporary,self.binary)
            finally:temporary.unlink(missing_ok=True)
            directory=os.open(self.binary.parent,os.O_DIRECTORY|os.O_CLOEXEC)
            try:os.fsync(directory)
            finally:os.close(directory)
        entry=dict(entry,phase='rolled-back',errorCode='runtime_update_rolled_back',updatedAt=int(time.time()*1000))
        atomic(journal/'journal.json',entry)
    def recovery(self,request):
        require(set(request)=={'version','action','operationId'} and request['version']==VERSION,'supervisor_recovery_request_invalid')
        operation=request['operationId'];require(isinstance(operation,str) and SAFE.fullmatch(operation),'supervisor_operation_invalid')
        self.reap();directory=self.recovery_root/operation;private_directory(directory)
        if request['action']=='cancel-recovery':
            child=self.recoveries.get(operation)
            (directory/'cancelled').touch(mode=0o600)
            if child and child.poll() is None:
                try:os.killpg(child.pid,signal.SIGTERM)
                except ProcessLookupError:pass
                self.cancelled.setdefault(operation,time.monotonic())
            return dict(version=VERSION,status='accepted',operationId=operation)
        require(not self.alive(),'runtime_supervisor_runtime_not_quiesced')
        config=load_private(directory/'config.json');binding=config.get('supervisorBinding')
        require(isinstance(binding,dict) and set(binding)=={'workspaceId','generation','storageIncarnationId'},'supervisor_recovery_binding_required')
        require(config.get('operationId')==operation and config.get('workspaceId')==binding['workspaceId'],'supervisor_recovery_binding_invalid')
        require(type(binding['generation']) is int and binding['generation']>0 and isinstance(binding['storageIncarnationId'],str),'supervisor_recovery_binding_invalid')
        if self.record:
            require(all(self.record['identity'].get(key)==value for key,value in binding.items()),'runtime_supervisor_fenced')
        else:require(config.get('mode')=='restore','runtime_supervisor_recovery_unbound')
        require(config.get('home')==str(self.data.parent) and config.get('repositoriesPath')==str(self.checkout),'supervisor_recovery_layout_invalid')
        # A repeated handoff must not touch the data directory: an in-flight
        # capture fingerprints it, and a rewrite fails that capture.
        if self.recovery_binding!=binding or not self.recovery_binding_path.exists():atomic(self.recovery_binding_path,binding)
        self.recovery_binding=binding
        child=self.recoveries.get(operation)
        if child is None or child.poll() is not None:
            require(not(directory/'cancelled').exists(),'supervisor_recovery_cancelled')
            env=dict(self.base_env,ZUSE_RECOVERY_STATUS_ROOT=str(self.recovery_root))
            log=os.open(directory/'helper.log',os.O_WRONLY|os.O_APPEND|os.O_CREAT|os.O_NOFOLLOW|os.O_CLOEXEC,0o600)
            parent=os.getpid()
            try:child=subprocess.Popen([str(self.recovery_launcher),operation,'--foreground'],env=env,stdin=subprocess.DEVNULL,stdout=log,stderr=log,preexec_fn=lambda:child_session(parent),close_fds=True)
            finally:os.close(log)
            self.recoveries[operation]=child
        return dict(version=VERSION,status='accepted',operationId=operation,childPid=child.pid)
    def repair(self,request):
        require(self.repair_module is not None,'runtime_repair_unavailable')
        action=request.get('action');extra={'commandIds','resumeOperationId'} if action=='repair-start' else set()
        allowed={'version','action','operationId','workspaceId','generation','storageIncarnationId','apiUrl'}|extra
        require(set(request)==allowed,'runtime_repair_request_invalid')
        launch=dict(request);launch.pop('commandIds',None);launch.pop('resumeOperationId',None)
        launch.update(action='launch',retained=True)
        identity,operation=validated(launch,self.status_root)
        require(self.record and self.record['identity']==identity,'runtime_repair_identity_fenced')
        require(not any(child.poll() is None for child in self.recoveries.values()),'runtime_repair_recovery_busy')
        self.reap();record=self.repairs.get(operation)
        if record:require(record['identity']==identity,'runtime_repair_identity_fenced')
        if record is None:
            require(action=='repair-stop','runtime_repair_operation_missing')
            require(not any(r.get('phase')!='ready' for r in self.repairs.values()),'runtime_repair_in_progress')
            # Keep one full active receipt; old completed operations remain small
            # immutable no-op receipts so lost stop replies cannot kill a new PID.
            self.repairs={k:{key:v[key] for key in ('identity','phase','originalChildPid','childPid','graceful','resumeOperationId','startFingerprint','supervisorNonce') if key in v} for k,v in list(self.repairs.items())[-7:]}
            alive=self.alive();original=self.child.pid if self.child is not None else None
            record=dict(identity=identity,phase='stopping' if alive else 'stopped',originalChildPid=original,childPid=None,graceful=False,startedAt=time.time(),supervisorNonce=self.nonce)
            self.repairs[operation]=record;atomic(self.repairs_path,self.repairs)
            if alive:
                try:self.child.send_signal(signal.SIGINT)
                except ProcessLookupError:pass
        if record['phase']=='stopping':
            if not self.alive():
                record.update(phase='stopped',graceful=self.child is not None and self.child.returncode==0)
                atomic(self.repairs_path,self.repairs)
            elif action=='repair-stop' and time.time()-record['startedAt']>=10:
                record['forced']=True;atomic(self.repairs_path,self.repairs)
                self.repair_module.retire_owned(os.getpid())
                self.reap();record.update(phase='stopped',graceful=False);atomic(self.repairs_path,self.repairs)
        if record['phase']=='starting':
            require(record.get('supervisorNonce')==self.nonce and self.alive() and self.child.pid!=record.get('originalChildPid'),'runtime_repair_launch_outcome_uncertain')
            record.update(phase='ready',childPid=self.child.pid);atomic(self.repairs_path,self.repairs)
        if action=='repair-start' and record['phase']!='ready':
            require(record.get('supervisorNonce')==self.nonce,'runtime_repair_supervisor_incarnation_uncertain')
            resume=request['resumeOperationId'];commands=request['commandIds']
            require(isinstance(resume,str) and SAFE.fullmatch(resume),'runtime_repair_resume_invalid')
            require(isinstance(commands,list) and len(commands)<=128 and len(set(commands))==len(commands) and all(isinstance(c,str) and SAFE.fullmatch(c) for c in commands),'runtime_repair_commands_invalid')
            fingerprint=hashlib.sha256(canonical(request)).hexdigest()
            require(record.get('startFingerprint',fingerprint)==fingerprint,'runtime_repair_operation_conflict')
            if record['phase']=='starting' and self.alive() and self.child.pid!=record.get('originalChildPid'):
                record.update(phase='ready',childPid=self.child.pid);atomic(self.repairs_path,self.repairs)
            else:
                require(record['phase'] in ('stopped','starting'),'runtime_repair_shutdown_pending')
                # Root tools/setsid grandchildren must be retired, not merely the
                # original Rust PID. No new process may start before this fence.
                self.repair_module.retire_owned(os.getpid())
                lock=os.open(self.data/'.workspace-runtime.lock',os.O_RDWR|os.O_NOFOLLOW|os.O_CLOEXEC)
                try:
                    meta=os.fstat(lock);require(stat.S_ISREG(meta.st_mode) and meta.st_uid==os.getuid() and not meta.st_mode&0o077,'runtime_repair_lock_invalid')
                    fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
                    recovery=self.repair_module.reconcile(self.data,identity,commands)
                    wake=self.data/'.runtime-memory/wake.sock'
                    if wake.exists():
                        meta=wake.lstat();require(stat.S_ISSOCK(meta.st_mode) and meta.st_uid==os.getuid() and not meta.st_mode&0o077,'runtime_repair_memory_socket_invalid');wake.unlink()
                    record.update(phase='starting',startFingerprint=fingerprint,resumeOperationId=resume,recovery=recovery)
                    atomic(self.repairs_path,self.repairs)
                finally:os.close(lock)
                self.repair_launch=True
                try:started=self.launch(dict(launch,operationId=resume))
                finally:self.repair_launch=False
                record.update(phase='ready',childPid=started['childPid']);atomic(self.repairs_path,self.repairs)
        if action=='repair-start' and record['phase']=='ready' and record.get('startFingerprint'):
            require(record['startFingerprint']==hashlib.sha256(canonical(request)).hexdigest(),'runtime_repair_operation_conflict')
        return dict(version=VERSION,operationId=operation,workspaceId=identity['workspaceId'],generation=identity['generation'],storageIncarnationId=identity['storageIncarnationId'],phase=record['phase'],originalChildPid=record.get('originalChildPid'),childPid=record.get('childPid'),graceful=record.get('graceful',False),**({'recovery':record['recovery']} if 'recovery' in record else {}))
    def handle(self,request):
        if request=={'version':VERSION,'action':'ping'}:return self.ping()
        if isinstance(request,dict) and request.get('action')=='publication-stop':return self.publication_stop(request)
        if isinstance(request,dict) and request.get('action')=='prepare-recreation':
            require(self.recreation_module is not None,'runtime_recreation_unavailable')
            return self.recreation_module.prepare(self,request,require=require,atomic=atomic,load_private=load_private)
        if isinstance(request,dict) and request.get('action') in ('recover','cancel-recovery'):return self.recovery(request)
        if isinstance(request,dict) and request.get('action') in ('repair-stop','repair-status','repair-start'):return self.repair(request)
        return self.launch(request)
    def stale_socket(self):
        # The held visible flock is necessary but does not authorize deleting a
        # replacement listener which owns a different lock inode.
        if not os.path.lexists(self.socket_path):return
        before=self.socket_path.lstat()
        require(stat.S_ISSOCK(before.st_mode) and before.st_uid==os.getuid() and stat.S_IMODE(before.st_mode)==0o600,'supervisor_socket_invalid')
        with socket.socket(socket.AF_UNIX,socket.SOCK_STREAM) as probe:
            probe.settimeout(.25)
            try:probe.connect(str(self.socket_path))
            except OSError as error:require(error.errno in (errno.ECONNREFUSED,errno.ENOENT),'supervisor_socket_uncertain')
            else:raise Rejected('supervisor_socket_live')
        after=self.socket_path.lstat();require((before.st_dev,before.st_ino)==(after.st_dev,after.st_ino),'supervisor_socket_changed')
        self.socket_path.unlink()
    def remove_owned_socket(self,parent_identity,socket_identity):
        try:
            parent=self.ipc.lstat();current=self.socket_path.lstat()
            if stat.S_ISDIR(parent.st_mode) and (parent.st_dev,parent.st_ino)==parent_identity and stat.S_ISSOCK(current.st_mode) and (current.st_dev,current.st_ino)==socket_identity:self.socket_path.unlink()
        except FileNotFoundError:pass
    def run(self):
        lock=os.open(self.ipc/'supervisor.lock',os.O_RDWR|os.O_CREAT|os.O_NOFOLLOW|os.O_CLOEXEC,0o600)
        fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        self.stale_socket()
        server=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM);server.bind(str(self.socket_path));os.chmod(self.socket_path,0o600);server.listen(8);server.settimeout(1)
        parent=self.ipc.lstat();owned_socket=self.socket_path.lstat();parent_identity=(parent.st_dev,parent.st_ino);socket_identity=(owned_socket.st_dev,owned_socket.st_ino)
        atomic(self.ipc/'supervisor.json',dict(version=VERSION,bootNonce=self.nonce,residentPid=os.getpid()))
        def stop(*_):self.stopping=True;self.signalled=True
        signal.signal(signal.SIGTERM,stop);signal.signal(signal.SIGINT,stop)
        try:self.resume_after_restart()
        except Exception as error:log('runtime_relaunch_failed',error=type(error).__name__)
        try:
            while not self.stopping:
                self.reap()
                try:self.watch_update()
                except Exception as error:print(json.dumps(dict(event='runtime_update_watchdog_failed',error=type(error).__name__)),file=sys.stderr,flush=True)
                try:self.watch_runtime()
                except Exception as error:log('runtime_relaunch_failed',error=type(error).__name__)
                for operation,started in list(self.cancelled.items()):
                    child=self.recoveries.get(operation)
                    if child and child.poll() is None and time.monotonic()-started>5:
                        try:os.killpg(child.pid,signal.SIGKILL)
                        except ProcessLookupError:pass
                    if child is None or child.poll() is not None:self.cancelled.pop(operation,None)
                try:connection,_=server.accept()
                except socket.timeout:continue
                with connection:
                    connection.settimeout(10)
                    try:
                        _,uid,_=struct.unpack('3i',connection.getsockopt(socket.SOL_SOCKET,socket.SO_PEERCRED,12))
                        require(uid in (0,os.getuid()),'supervisor_peer_rejected')
                        payload=bytearray()
                        while b'\n' not in payload:
                            block=connection.recv(min(4096,LIMIT+1-len(payload)))
                            require(block and len(payload)+len(block)<=LIMIT,'supervisor_frame_invalid');payload.extend(block)
                        request=json.loads(payload.split(b'\n',1)[0]);response=self.handle(request)
                    except Rejected as error:response={'version':VERSION,'error':str(error)}
                    except Exception:response={'version':VERSION,'error':'runtime_supervisor_request_failed'}
                    try:connection.sendall(canonical(response)+b'\n')
                    except OSError:pass
        finally:
            server.close();self.remove_owned_socket(parent_identity,socket_identity)
            children=([self.child] if self.child else [])+list(self.recoveries.values())
            for child in children:
                if child.poll() is None:
                    try:os.killpg(child.pid,signal.SIGINT)
                    except ProcessLookupError:pass
            deadline=time.monotonic()+5
            while time.monotonic()<deadline and any(child.poll() is None for child in children):time.sleep(.05)
            for child in children:
                if child.poll() is None:
                    try:os.killpg(child.pid,signal.SIGKILL)
                    except ProcessLookupError:pass
                child.wait()
            os.close(lock)

def rpc(data,request,connect_timeout=3):
    address=data/'.runtime-supervision/control.sock'
    deadline=time.monotonic()+connect_timeout
    while True:
        client=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)
        try:
            client.settimeout(max(.01,min(10,deadline-time.monotonic())))
            client.connect(str(address))
            break
        except OSError as error:
            client.close()
            # Provider command-ready is earlier than native service-ready. It is
            # safe to wait BEFORE sending anything, never after uncertain send.
            if error.errno not in (errno.ENOENT,errno.ECONNREFUSED) or time.monotonic()>=deadline:raise
            time.sleep(min(.05,max(0,deadline-time.monotonic())))
    with client:
        client.settimeout(10);client.sendall(canonical(request)+b'\n')
        response=bytearray()
        while b'\n' not in response:
            block=client.recv(min(4096,LIMIT+1-len(response)))
            require(block and len(response)+len(block)<=LIMIT,'supervisor_response_invalid');response.extend(block)
    value=json.loads(response.split(b'\n',1)[0]);require('error' not in value,value.get('error','runtime_supervisor_rejected'));return value

AGENT_RECORD='cloud-agent-executable'
HARNESS_RELEASES=Path('/opt/zuse/harnesses/releases')

def warm_agent(data,releases=HARNESS_RELEASES):
    """Start reading the selected agent's executable at boot, before the
    runtime starts. A computer that restarted without its memory (Daytona,
    Boat after ten minutes) otherwise pages a ~300 MB binary in from a cold,
    lazily restored disk at the first prompt. Best effort; returns the reader
    process. A separate process, not a thread, so it can never overlap the
    supervisor's fork-with-preexec launches."""
    try:
        # The record is task-writable: never follow a link, never block on a
        # FIFO, and read a bounded path.
        fd=os.open(data/AGENT_RECORD,os.O_RDONLY|os.O_NOFOLLOW|os.O_NONBLOCK|os.O_CLOEXEC)
        try:
            if not stat.S_ISREG(os.fstat(fd).st_mode):return None
            raw=os.read(fd,4097)
        finally:os.close(fd)
        if len(raw)>4096:return None
        target=Path(raw.decode().strip()).resolve(strict=True)
        root=releases.resolve(strict=True)
        if root not in target.parents or not stat.S_ISREG(target.stat().st_mode):return None
    except (OSError,ValueError,RuntimeError):return None
    try:return subprocess.Popen(['cat',str(target)],stdin=subprocess.DEVNULL,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,close_fds=True)
    except OSError:return None

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--version',action='store_true')
    parser.add_argument('--data-dir',type=Path,default=Path(os.environ.get('ZUSE_USER_DATA','/home/zuse/.zuse-data')))
    parser.add_argument('--workspace-root',type=Path,default=Path(os.environ.get('ZUSE_CLOUD_WORKSPACE_ROOT','/home/zuse/workspace')))
    parser.add_argument('--status-dir',type=Path,default=Path(os.environ.get('ZUSE_WORKSPACE_RUNTIME_STATUS_DIR','/var/lib/zuse/workspace')))
    parser.add_argument('--launcher',type=Path,default=Path('/usr/local/lib/zuse/launch-rust-runtime'))
    parser.add_argument('--binary',type=Path,default=Path(os.environ.get('ZUSE_RUNTIME_BINARY','/usr/local/bin/zuse-cloud-runtime')))
    parser.add_argument('--recovery-root',type=Path,default=Path(os.environ.get('ZUSE_RECOVERY_STATUS_ROOT','/var/lib/zuse/recovery')))
    parser.add_argument('--recovery-launcher',type=Path,default=Path('/usr/local/lib/zuse/launch-rust-recovery'))
    parser.add_argument('--update-state',type=Path,default=UPDATE_STATE)
    parser.add_argument('--update-helper',type=Path,default=UPDATE_HELPER)
    parser.add_argument('--update-layout',choices=('auto','root','owned'),default='auto')
    parser.add_argument('--operation-id')
    parser.add_argument('action',nargs='?',choices=('serve','launch','ping','recover','cancel-recovery','rpc'))
    args=parser.parse_args()
    if args.version:print('zuse-runtime-supervisor 1');return
    require(args.action is not None,'supervisor_action_required')
    if args.action=='serve':
        if os.getuid()==0:
            account=pwd.getpwnam('zuse');os.initgroups(account.pw_name,account.pw_gid);os.setgid(account.pw_gid);os.setuid(account.pw_uid)
        os.umask(0o077)
        warm_agent(args.data_dir)
        supervisor=Supervisor(args.data_dir,args.workspace_root,args.status_dir,args.launcher,args.binary,args.recovery_root,args.recovery_launcher,args.update_state,args.update_helper,args.update_layout)
        supervisor.run()
        # A stray signal (an agent's `pkill`) must not leave the computer
        # without a supervisor: this status makes the unit restart it.
        if supervisor.signalled and supervisor.record is not None:raise SystemExit(SIGNALLED_EXIT)
        return
    if args.action=='rpc':
        payload=sys.stdin.buffer.read(LIMIT+1);require(len(payload)<=LIMIT,'supervisor_frame_invalid')
        print(json.dumps(rpc(args.data_dir,json.loads(payload))));return
    if args.action=='ping':print(json.dumps(rpc(args.data_dir,{'version':VERSION,'action':'ping'})));return
    if args.action in ('recover','cancel-recovery'):
        rpc(args.data_dir,dict(version=VERSION,action=args.action,operationId=args.operation_id));return
    request=dict(version=VERSION,action='launch',operationId=os.environ.get('ZUSE_RUNTIME_RESUME_OPERATION_ID') or os.environ.get('ZUSE_RUNTIME_OPERATION_ID'),
        workspaceId=os.environ.get('ZUSE_CLOUD_WORKSPACE_ID'),generation=int(os.environ.get('ZUSE_RUNTIME_GENERATION','0')),
        storageIncarnationId=os.environ.get('ZUSE_STORAGE_INCARNATION_ID'),apiUrl=os.environ.get('ZUSE_API_URL'),
        retained=os.environ.get('ZUSE_RUNTIME_RETAINED')=='true')
    if not request['retained']:request['bootTokenFile']=os.environ.get('ZUSE_RUNTIME_BOOT_TOKEN_FILE')
    result=rpc(args.data_dir,request);require(result.get('status')=='accepted','runtime_supervisor_not_accepted')

REASON=re.compile(r'[a-z][a-z0-9_-]{0,63}\Z')

def refusal(error):
    """The one stderr line a refused client call exits with. The server logs
    it as the launch failure reason, so a refusal names its code
    (`runtime_supervisor_runtime_not_quiesced`, `supervisor_recovery_cancelled`)
    and nothing else ever ends the output, not even a traceback."""
    if isinstance(error,Rejected) and REASON.match(str(error)):return str(error)
    if isinstance(error,(Rejected,OSError,ValueError,subprocess.SubprocessError)):return 'runtime_supervisor_handoff_failed'
    return 'runtime_supervisor_client_failed'

if __name__=='__main__':
    try:main()
    except Exception as error:
        # The long-lived server keeps its traceback for its own log.
        if 'serve' in sys.argv[1:] and not isinstance(error,Rejected):raise
        raise SystemExit(refusal(error)) from None
