// Actual compiled GPUI/WASM presentation against a disposable scoped RPC fixture.
// Provider/account and financial authority are covered by the Rust/PG fixtures.
import assert from 'node:assert/strict';
import {browser,artifact,sleep} from './harness.mjs';
import {workspaceServer} from './fixtures/workspace-server.mjs';

let fixture,page,stage='start';
async function until(predicate) {
  for(let n=0;n<100;n++) {
    const state=await fixture.inspect();
    if(predicate(state))return state;
    await sleep(100);
  }
  throw new Error(`Workspace browser deadline: ${stage}`);
}
async function click(x,y){
  page.run(['mouse','move',String(x),String(y)]);await sleep(100);
  page.run(['mouse','down']);await sleep(100);
  page.run(['mouse','up']);await sleep(200);
}
async function openSettings(){await click(110,976);await click(100,906);}
async function back(){await click(120,17);}
function type(text){page.run(['keyboard','inserttext',text]);}
function journals(){return page.evaluate(`(()=>{const rows=[];for(let n=0;n<localStorage.length;n++){const key=localStorage.key(n);if(key.startsWith('zuse.browser-drafts.v1.'))rows.push({key,value:JSON.parse(localStorage.getItem(key))});}return rows;})()`);}

try {
  fixture=await workspaceServer();page=browser('workspace-flow');page.open(fixture.url);
  await until(state=>state.requests.some(row=>row.method==='CloudWorkspaceTeam'&&row.admitted));
  stage='solo-draft';await click(550,890);type('Solo private draft');await sleep(200);
  assert.ok(journals().some(row=>row.key.includes('.profile.profile-solo.')&&JSON.stringify(row.value).includes('Solo private draft')));
  stage='upload-start';
  const pasted=page.evaluate(`(()=>{const data=new DataTransfer();data.items.add(new File(['original-workspace file'],'uploaded-note.txt',{type:'text/plain'}));const event=new ClipboardEvent('paste',{clipboardData:data,bubbles:true,cancelable:true});document.dispatchEvent(event);return event.defaultPrevented;})()`);
  assert.equal(pasted,true);
  await until(state=>state.uploads.length===1);
  stage='switch-team';page.run(['press','Control+Alt+w']);await sleep(150);page.screenshot('workspace-browser-switcher.png');page.run(['press','ArrowDown']);page.run(['press','Enter']);
  await until(state=>state.organization==='team'&&state.requests.some(row=>row.method==='WatchChats'&&row.organization==='team'&&row.admitted));
  stage='upload-complete-in-original';await fixture.releaseUploads();
  await until(state=>state.uploads[0]?.completed);
  for(let attempt=0;attempt<50&&!journals().some(row=>row.key.includes('.profile.profile-solo.')&&JSON.stringify(row.value).includes('/fixture/solo/uploaded-note.txt'));attempt++)await sleep(100);
  assert.ok(journals().some(row=>row.key.includes('.profile.profile-solo.')&&JSON.stringify(row.value).includes('/fixture/solo/uploaded-note.txt')));
  assert.ok(journals().filter(row=>row.key.includes('.profile.profile-team.')).every(row=>!JSON.stringify(row.value).includes('/fixture/solo/uploaded-note.txt')));
  stage='invite';await openSettings();await click(690,385);type('teammate@example.invalid');await click(1084,385);
  await until(state=>state.invitations.some(row=>row.email==='teammate@example.invalid'));
  page.screenshot('workspace-browser-team.png');
  stage='team-draft';await back();await click(550,890);type('Team private draft');await sleep(200);
  const drafts=journals();
  assert.ok(drafts.some(row=>row.key.includes('.profile.profile-team.')&&JSON.stringify(row.value).includes('Team private draft')));
  assert.ok(drafts.filter(row=>row.key.includes('.profile.profile-team.')).every(row=>!JSON.stringify(row.value).includes('Solo private draft')));
  stage='create';await openSettings();page.run(['set','viewport','1280','2600']);await sleep(600);page.screenshot('workspace-browser-create.png');await click(723,1054);type('Partner workspace');await click(1076,1054);
  const created=await until(state=>state.workspaces.some(row=>row.name==='Partner workspace')&&state.organization.startsWith('created-'));
  assert.ok(created.requests.some(row=>row.method==='CloudWorkspaceCreate'&&row.organization==='team'&&row.params.idempotencyKey));
  stage='return';await until(state=>state.requests.some(row=>row.method==='CloudWorkspaceTeam'&&row.organization===state.organization&&row.organization.startsWith('created-')));await sleep(600);page.screenshot('workspace-browser-return.png');await click(1076,673);
  await until(state=>state.organization==='solo'&&state.requests.filter(row=>row.method==='WatchChats'&&row.organization==='solo'&&row.admitted).length>=2);
  page.run(['set','viewport','1280','1000']);await sleep(600);await back();page.screenshot('workspace-browser-solo-restored.png');
  stage='shortcuts';await click(210,940);await click(100,127);page.screenshot('workspace-browser-shortcuts.png');
  await click(1000,297);page.run(['press','Control+a']);type('mod-alt-o');await click(1148,297);
  assert.ok(page.evaluate(`JSON.parse(localStorage.getItem('zuse.workspace.preferences.v1')).keyboardShortcuts.some(rule=>rule.command==='switch-workspace'&&rule.key==='mod-alt-o')`));
  await back();await click(550,890);
  stage='custom-shortcut';page.run(['press','Control+Alt+o']);page.run(['press','ArrowDown']);page.run(['press','Enter']);
  await until(state=>state.organization==='team'&&state.requests.filter(row=>row.method==='CloudWorkspaceTeam'&&row.organization==='team').length>=2);await sleep(400);
  await click(550,890);page.run(['press','Control+Alt+o']);page.run(['press','ArrowUp']);page.run(['press','Enter']);
  await until(state=>state.organization==='solo'&&state.requests.filter(row=>row.method==='CloudWorkspaceTeam'&&row.organization==='solo').length>=3);await sleep(400);
  stage='authority-unknown';await fixture.setAccess('unknown');await sleep(200);
  assert.ok(journals().some(row=>row.key.includes('.profile.profile-solo.')&&JSON.stringify(row.value).includes('Solo private draft')));
  stage='authority-revoked';const watches=(await fixture.inspect()).requests.filter(row=>row.method==='WatchChats').length;await fixture.setAccess('revoked');await sleep(300);
  stage='authority-restored';await fixture.setAccess('available');
  await until(state=>state.requests.filter(row=>row.method==='WatchChats').length>watches);
  const final=await fixture.inspect();
  assert.ok(final.requests.filter(row=>row.method==='WatchChats').every(row=>row.admitted));
  const report={compiledGpuiWasm:true,fixtureAuthority:true,liveWorkOS:false,liveStripe:false,
    workspaceSwitch:true,keyboardWorkspaceSwitch:true,workspaceSettingsViaDropdown:true,customShortcutSettings:true,customShortcutPersistenceAndActivation:true,confirmedRevocationRecovery:true,scopedPrivateRequests:true,workspaceCreation:true,emailInvitation:true,
    profileDraftStorageIsolated:true,capturedUploadFinishesInOriginalWorkspace:true,lateUploadRecoveryIsolated:true,workspaceReturn:true,paidModelCalls:0};
  artifact('workspace-browser-acceptance.json',report);console.log(JSON.stringify(report));
}catch(error){
  try{page?.screenshot('workspace-browser-failure.png');}catch{}
  artifact('workspace-browser-failure.json',{stage,error:error.message,state:await fixture?.inspect()});
  console.error(`Workspace browser ${stage}: ${error.message}`);process.exitCode=1;
}finally{page?.close();await fixture?.close();}
