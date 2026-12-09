// Browser presentation fixture, not a substitute for WorkOS/Stripe qualification.
// It serves the compiled client and scoped RPC replies without external accounts.
import http from 'node:http';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import {fork} from 'node:child_process';
import {fileURLToPath} from 'node:url';

async function serve() {
  let organization = 'solo';
  let generation = 1;
  const bindings = new Map();
  const profile = () => { const result={profileId:`profile-${organization}`,profileBinding:`binding-${organization}-${generation}`};bindings.set(result.profileBinding,organization);return result; };
  const uploads=[];
  const pendingUploads=[];
  const workspaces = [
    {id:'solo',name:'Solo workspace',role:'owner',membershipId:'membership-solo'},
    {id:'team',name:'Team workspace',role:'owner',membershipId:'membership-team'},
  ];
  const members = [
    {id:'owner',userId:'alice',displayName:'Alice',email:'alice@example.invalid',status:'active',role:'owner'},
    {id:'admin',userId:'bruno',displayName:'Bruno Silva',email:'bruno@example.invalid',status:'active',role:'admin'},
    {id:'member',userId:'chen',displayName:'Chen Wei',email:'chen@example.invalid',status:'active',role:'member'},
    {id:'developer',userId:'dana',displayName:'Dana Okafor',email:'dana@example.invalid',status:'active',role:'developer'},
  ];
  const invitations = [{id:'invite-erin',email:'erin@example.invalid',state:'pending'}];
  const incomingInvitations = process.env.ZUSE_FIXTURE_WORKSPACE_INVITATION === '1'
    ? [{id:'invite-alice',workspaceId:'invited-team',workspaceName:'Studio Team',
        inviterName:'Bruno Silva',role:'member',expiresAt:new Date(Date.now()+86_400_000).toISOString()}]
    : [];
  // Workspace defaults ("New chats start"), per organization.
  const workspaceDefaults = new Map();
  // Cloud chat sharing: Alice (owner) created every fixture chat. Mutable, revision-bumped policy.
  const chatSharing={audience:'private',permission:'view',grants:[],revision:1};
  const sharingReply=workspaceId=>{
    const person=id=>members.find(member=>member.id===id);
    const grants=chatSharing.grants.filter(grant=>person(grant.membershipId)).map(grant=>({...grant,displayName:person(grant.membershipId).displayName,email:person(grant.membershipId).email}));
    return {workspaceId,audience:chatSharing.audience,permission:chatSharing.permission,revision:chatSharing.revision,canManage:true,yourPermission:'edit',
      workspaceName:workspaces.find(row=>row.id===organization)?.name??'Workspace',
      creator:{membershipId:'owner',displayName:'Alice',email:'alice@example.invalid'},grants,
      candidates:members.filter(member=>member.id!=='owner'&&!chatSharing.grants.some(grant=>grant.membershipId===member.id)).map(member=>({membershipId:member.id,displayName:member.displayName,email:member.email}))};
  };
  const requests = [];
  const sockets = new Set();
  const accounts = new Map();
  const accessWatchers = new Map();
  const access = new Map();
  const account = () => ({user:{id:'alice',email:'alice@example.invalid',name:'Alice'},orgId:organization});
  // Billing: the workspace shares one Cloud plan ($20, 33,600 machine minutes); usage is attributed per member.
  const DAY=86_400_000;
  const periodStart=Date.now()-17*DAY,periodEnd=periodStart+30*DAY;
  // [membership, user, kind, usage kind, resource, day, machine minutes]
  const usageRows=[
    ['owner','alice','workspace',null,'ws-alice-1',1,6_200],['owner','alice','build',null,'img-build-1',4,850],
    ['admin','bruno','workspace',null,'ws-bruno-1',3,7_400],['member','chen','workspace',null,'ws-chen-1',8,2_900],
    ['member','chen','snapshot','snapshot-storage','img-snapshot-1',14,0],
    ['developer','dana','workspace',null,'ws-dana-1',10,1_200],
  ];
  const minuteMicros=minutes=>Math.round(minutes*20_000_000/33_600);
  const usageItems=()=>usageRows.filter(row=>organization==='team'||row[0]==='owner').map(([member,user,kind,usageKind,resource,day,minutes],n)=>({
    workspaceId:`workspace-${organization}`,creatorUserId:user,creatorMembershipId:member,entryId:`usage-${organization}-${n}`,
    resourceKind:kind,...(usageKind?{usageKind}:{}),resourceId:resource,provider:'cloud',
    startedAt:periodStart+day*DAY+3_600_000,endedAt:periodStart+day*DAY+3_600_000+Math.max(1,Math.round(minutes/4))*60_000,
    vcpuCount:4,memoryMib:16384,providerCostMicros:minuteMicros(minutes),status:'confirmed',
    ...(kind==='snapshot'?{}:{awakeMs:Math.round(minutes/4)*60_000,machineRate:4,machineMinutes:minutes})}));
  const billingSummary=()=>{const minutes=usageItems().reduce((sum,row)=>sum+(row.machineMinutes??0),0),used=minuteMicros(minutes);return {
    currency:'USD',status:'active',periodStart,periodEnd,basePriceMicros:20_000_000,includedProviderCostMicros:20_000_000,providerCostMicros:used,
    storageCostMicros:0,includedUsedMicros:Math.min(used,20_000_000),includedRemainingMicros:Math.max(0,20_000_000-used),overageProviderCostMicros:Math.max(0,used-20_000_000),overageChargeMicros:0,
    overageCapMicros:25_000_000,markupBasisPoints:0,currentInvoiceEstimateMicros:20_000_000,usageProvisional:false,
    plan:{planId:'cloud',planName:'Cloud',priceMicros:20_000_000,trial:false,renewsAt:periodEnd,includedMachineMinutes:33_600,usedMachineMinutes:minutes,
      remainingMachineMinutes:Math.max(0,33_600-minutes),extraMachineMinutes:Math.max(0,minutes-33_600),extraChargeMicros:0,overageCapMicros:25_000_000,
      payAsYouGo:true,usageHold:false,defaultMachineRate:4,maxVcpus:4,maxMemoryMib:16384}};};
  let memberLimits={revision:1,defaultMachineMinutes:8_000,overrides:[{membershipId:'admin',machineMinutes:null},{membershipId:'developer',machineMinutes:1_000}]};
  const memberLimitsReply=()=>{const used=new Map();for(const row of usageItems())used.set(row.creatorMembershipId,(used.get(row.creatorMembershipId)??0)+(row.machineMinutes??0));
    return {...memberLimits,usage:[...used].map(([membershipId,minutes])=>{const own=memberLimits.overrides.find(o=>o.membershipId===membershipId);const limit=own?own.machineMinutes:memberLimits.defaultMachineMinutes;
      return {membershipId,usedMachineMinutes:minutes,...(limit==null?{}:{limitMachineMinutes:limit}),limited:limit!=null&&minutes>=limit};})};};
  // Cloud computer pages. ZUSE_FIXTURE_CLOUD_ROLE=member shows a member's
  // read-only view of the shared machine and repository setup.
  const cloudRole=process.env.ZUSE_FIXTURE_CLOUD_ROLE??'owner';
  const cloudEditor=['owner','admin','developer'].includes(cloudRole);
  const HOUR=3_600_000;
  const cloudProjects=()=>[
    {projectId:'proj-web',repositoryIdentity:'github.com/acme/web',repositoryUrl:'https://github.com/acme/web',displayName:'acme/web',defaultBranch:'main',visibility:'private',state:'ready',activeBuilds:{},latestBuilds:{},createdAt:Date.now()-20*DAY,updatedAt:Date.now()-DAY},
    {projectId:'proj-api',repositoryIdentity:'github.com/acme/api',repositoryUrl:'https://github.com/acme/api',displayName:'acme/api',defaultBranch:'main',visibility:'private',state:'ready',activeBuilds:{},latestBuilds:{},createdAt:Date.now()-12*DAY,updatedAt:Date.now()-2*DAY},
    ...(organization==='team'?[{projectId:'proj-docs',repositoryIdentity:'github.com/acme/docs',repositoryUrl:'https://github.com/acme/docs',displayName:'acme/docs',defaultBranch:'main',visibility:'public',state:'ready',activeBuilds:{},latestBuilds:{},createdAt:Date.now()-5*DAY,updatedAt:Date.now()-5*DAY}]:[]),
  ];
  const githubRepo=(name,priv,desc)=>({nameWithOwner:name,description:desc,sshUrl:`git@github.com:${name}.git`,httpsUrl:`https://github.com/${name}.git`,isPrivate:priv,defaultBranch:'main',updatedAt:new Date(Date.now()-DAY).toISOString()});
  const githubCatalog=()=>({configured:true,canManageInstallations:cloudEditor,user:{login:'alice-acme',name:'Alice',email:'alice@example.invalid'},
    installations:[{installationId:42,accountLogin:'acme',accountType:'Organization',repositorySelection:'selected',suspended:false}],
    repositories:[githubRepo('acme/web',true,'Customer web app'),githubRepo('acme/api',true,'Public API'),githubRepo('acme/docs',false,'Docs site'),githubRepo('acme/infra',true,'Terraform')]});
  const machineRecipe=(setupScript,instructions,skills=[])=>({version:1,setupScript,skills,instructions,files:[],setupTimeoutSeconds:1800});
  const machineVersions=[
    {revision:1,createdAt:Date.now()-14*DAY,actor:'bruno',recipe:machineRecipe('sudo apt-get install -y ripgrep jq','')},
    {revision:2,createdAt:Date.now()-6*DAY,actor:'alice',recipe:machineRecipe('sudo apt-get install -y ripgrep jq\ncurl -fsSL https://bun.sh/install | bash','Keep commits small and run the tests you touched.')},
    {revision:3,createdAt:Date.now()-2*DAY,actor:'dana',restoredFrom:null,recipe:machineRecipe('sudo apt-get install -y ripgrep jq\ncurl -fsSL https://bun.sh/install | bash\nnpm i -g pnpm@9','Keep commits small and run the tests you touched.\nPrefer pnpm over npm.')},
  ];
  let personalMachine={revision:2,instructions:'Explain changes briefly and ask before large refactors.',createdAt:Date.now()-3*DAY,
    skills:[{name:'release-notes',content:'---\nname: release-notes\ndescription: Writes release notes from merged pull requests\n---\n\nGroup changes by area and link each PR.'}]};
  const machineReply=()=>{const current=machineVersions.at(-1);return {revision:current.revision,recipe:current.recipe,createdAt:current.createdAt,imageState:'ready',
    image:{state:'ready',reason:'recipe',recipeRevision:current.revision,builtAt:current.createdAt+40*60_000,updatedAt:current.createdAt+40*60_000},
    canEdit:cloudEditor,
    history:[...machineVersions].reverse().map(v=>({revision:v.revision,createdAt:v.createdAt,byYou:v.actor==='alice',...(v.restoredFrom?{restoredFrom:v.restoredFrom}:{}),
      summary:[v.recipe.setupScript.trim()?'Setup script':null,v.recipe.instructions.trim()?'Instructions':null].filter(Boolean).join(' · ')||'Empty'})),
    ...(organization==='team'?{personal:personalMachine}:{})};};
  const envRecipe=(initialize,refresh,startup,environment,secretBindings=[])=>({version:1,scripts:{initialize,refresh},startup,environment,secretBindings,setupTimeoutSeconds:900});
  const environments=new Map([
    ['proj-web',[
      {revision:1,createdAt:Date.now()-10*DAY,source:'project',recipe:envRecipe('pnpm install',null,[],{})},
      {revision:2,createdAt:Date.now()-4*DAY,source:'project',recipe:envRecipe('pnpm install\npnpm db:migrate','pnpm install --frozen-lockfile',[{name:'web',command:'pnpm dev',port:3000,timeoutSeconds:60}],{NODE_ENV:'development'})},
      {revision:3,createdAt:Date.now()-5*HOUR,source:'project',recipe:envRecipe('pnpm install\npnpm db:migrate','pnpm install --frozen-lockfile',[{name:'web',command:'pnpm dev',port:3000,timeoutSeconds:60},{name:'worker',command:'pnpm worker',port:null,timeoutSeconds:60}],{NODE_ENV:'development',API_URL:'http://localhost:4000'},['sec-stripe'])},
    ]],
    ['proj-api',[{revision:1,createdAt:Date.now()-8*DAY,source:'project',recipe:envRecipe('cargo fetch',null,[],{RUST_LOG:'info'})}]],
  ]);
  const environmentReply=projectId=>{const versions=environments.get(projectId)??[];const current=versions.at(-1);
    return current?{projectId,revision:current.revision,source:current.source,recipe:current.recipe,createdAt:current.createdAt,canEdit:cloudEditor,
      history:[...versions].reverse().map(v=>({revision:v.revision,createdAt:v.createdAt,source:v.source,recipe:v.recipe}))}
      :{projectId,revision:0,source:'project',recipe:envRecipe(null,null,[],{}),createdAt:0,canEdit:cloudEditor};};
  const secretsReply=projectId=>({secrets:projectId==='proj-web'?[
      {secretId:'sec-stripe',name:'STRIPE_SECRET_KEY',revision:2,scope:'shared'},
      {secretId:'sec-sentry',name:'SENTRY_AUTH_TOKEN',revision:1,scope:'shared'},
      {secretId:'sec-gh',name:'GITHUB_TOKEN',revision:1,scope:'personal'}]:[],
    canEditShared:cloudEditor,personalAvailable:organization==='team'});
  function write(socket, value) {
    const body = Buffer.from(JSON.stringify(value));
    const header = body.length < 126 ? Buffer.from([0x81,body.length]) : Buffer.from([0x81,126,body.length>>8,body.length&255]);
    socket.write(Buffer.concat([header,body]));
  }
  function receive(socket, frame) {
    if (frame.cancel) { accounts.get(socket)?.delete(frame.id); accessWatchers.get(socket)?.delete(frame.id); return; }
    const {id,method,params={}} = frame;
    if (!method) return;
    const controls = new Set(['LocalDevice','EngineInfo','CloudAccountStatus','AuthStatus','SelectOrg']);
    const binding = params._zuseProfile;
    const admitted = binding===profile().profileBinding || (!binding && controls.has(method));
    requests.push({method,params,organization,admitted});
    if (!admitted) { write(socket,{id,err:'workspace_profile_changed'}); return; }
    const ok = value => write(socket,{id,ok:value});
    const item = value => write(socket,{id,item:value});
    const scoped = data => ({accountId:'alice',organizationId:organization,data});
    if ((method.startsWith('CloudWorkspace') || method.startsWith('CloudChatSharing')) &&
        (params.expectedAccountId!=='alice' || params.expectedOrganizationId!==organization)) {
      write(socket,{id,err:'workspace_scope_mismatch'}); return;
    }
    switch(method) {
      case 'LocalDevice': case 'EngineInfo': ok({deviceId:'00000000-0000-4000-8000-000000000011',workspaceScope:'local',...profile(),capabilities:['workspace-runtime-host-v1',`workspace-runtime-binding:${profile().profileBinding}`]}); break;
      case 'CloudAccountStatus': accounts.get(socket).add(id); item(account()); break;
      case 'CloudWorkspaceList': ok(scoped({workspaces})); break;
      case 'CloudWorkspaceInvitationsReceived': ok(scoped({invitations:incomingInvitations})); break;
      case 'CloudWorkspaceInvitationAccept':
      case 'CloudWorkspaceInvitationDecline': {
        const index = incomingInvitations.findIndex(row => row.id === params.invitationId);
        if (index < 0) { write(socket, {id,err:'Invitation unavailable'}); break; }
        const [invitation] = incomingInvitations.splice(index, 1);
        if (method === 'CloudWorkspaceInvitationDecline') {
          ok(scoped({invitationId:invitation.id,declined:true}));
          break;
        }
        const workspace = {id:invitation.workspaceId,name:invitation.workspaceName,
          role:invitation.role,membershipId:`membership-${invitation.workspaceId}`};
        workspaces.push(workspace);
        ok(scoped({invitationId:invitation.id,workspace}));
        break;
      }
      case 'CloudWorkspaceTeam': ok(scoped({role:organization==='team'?cloudRole:workspaces.find(row=>row.id===organization)?.role,membershipId:`membership-${organization}`,members:organization==='team'?members:members.slice(0,1),invitations:organization==='team'?invitations:[],resources:organization==='team'?[{resourceId:'machine-team-1',state:'ready',createdAt:Date.now()-5*86_400_000,providerCostMicros:4_820_000}]:[],defaults:workspaceDefaults.get(organization)??{newChatSharing:'private',revision:0,available:true}})); break;
      case 'CloudWorkspaceDefaultsUpdate': {
        const current=workspaceDefaults.get(organization)??{newChatSharing:'private',revision:0,available:true};
        if(params.expectedRevision!==current.revision){ write(socket,{id,err:'workspace_defaults_changed'}); break; }
        const next={newChatSharing:params.newChatSharing,revision:current.revision+1,available:true};
        workspaceDefaults.set(organization,next); ok(scoped(next)); break;
      }
      case 'SelectOrg':
        organization=params.organizationId;
        generation++;
        for (const [peer,ids] of accounts) for (const accountId of ids) write(peer,{id:accountId,item:account()});
        ok({orgId:organization,profileChanged:true,restartRequired:false,...profile()}); break;
      case 'CloudWorkspaceInvite':
        invitations.push({id:`invite-${invitations.length+1}`,email:params.email,state:'pending'});
        ok(scoped({invitation:invitations.at(-1)})); break;
      case 'CloudWorkspaceInviteRevoke':
        invitations.splice(invitations.findIndex(row=>row.id===params.invitationId),1);
        ok(scoped({revoked:true})); break;
      case 'CloudWorkspaceCreate': {
        const row={id:`created-${workspaces.length}`,name:params.name,role:'owner',membershipId:`membership-${workspaces.length}`};
        workspaces.push(row);ok(scoped({workspace:row}));break;
      }
      case 'CloudWorkspaceMemberUpdate':
        ok(scoped(params.previewOnly?{preview:{seatBilling:false,billableMembers:members.length},previewFingerprint:'flat-membership-preview'}:{updated:true})); break;
      case 'CloudBillingEntitlements': ok(scoped({entitlements:[{kind:'cloud-workspace',offerId:'cloud-starter-v1',status:'active',paidThrough:periodEnd}]})); break;
      case 'CloudBillingSummary': case 'CloudBillingSetCap': ok(scoped(billingSummary())); break;
      case 'CloudBillingUsage': ok(scoped({items:usageItems()})); break;
      case 'CloudPrepaidBalance': ok(scoped({available:true,creditCents:0,debitCents:0,currency:'usd'})); break;
      case 'CloudBillingMemberLimits': ok(scoped(memberLimitsReply())); break;
      case 'CloudBillingMemberLimitsUpdate':
        if (params.expectedRevision!==memberLimits.revision) { write(socket,{id,err:'Member limits changed elsewhere. Refresh and try again.'}); break; }
        memberLimits={revision:memberLimits.revision+1,defaultMachineMinutes:params.defaultMachineMinutes??null,overrides:params.overrides??[]};
        ok(scoped(memberLimitsReply())); break;
      case 'CloudBillingPortal': ok(scoped({portalUrl:'https://billing.example.invalid/portal'})); break;
      case 'CloudBillingCheckout': case 'CloudPrepaidCheckout': ok(scoped({checkoutUrl:'https://billing.example.invalid/checkout'})); break;
      case 'CloudWorkspaces': ok(scoped({workspaces:[]})); break;
      case 'CloudChatSharing': ok(scoped(sharingReply(params.workspaceId))); break;
      case 'CloudChatSharingUpdate':
        if (params.expectedRevision!==chatSharing.revision) { write(socket,{id,err:'chat_sharing_revision_conflict'}); break; }
        if ((params.grants??[]).some(grant=>!members.some(member=>member.id===grant.membershipId&&member.id!=='owner'))) { write(socket,{id,err:'chat_sharing_member_invalid'}); break; }
        Object.assign(chatSharing,{audience:params.audience,permission:params.permission,grants:params.grants??[],revision:chatSharing.revision+1});
        ok(scoped(sharingReply(params.workspaceId))); break;
      case 'CloudModelPolicy': case 'CloudModelPolicyUpdate': ok(scoped({revision:3,allowPersonalKeys:true,allowedModels:[]})); break;
      case 'CloudModelPreferences': ok(scoped({connections:organization==='solo'?[
        {connectionId:'conn-anthropic-me',agent:'claude',owner:'personal',priority:0,allowedModels:[],endpoint:null,protocol:null}]:[
        {connectionId:'conn-anthropic-me',agent:'claude',owner:'personal',priority:0,allowedModels:[],endpoint:null,protocol:null},
        {connectionId:'conn-openai-team',agent:'codex',owner:'workspace',priority:0,allowedModels:[],endpoint:null,protocol:null},
        {connectionId:'conn-gw',agent:'claude',owner:'workspace',priority:1,allowedModels:['claude-opus-5-5','claude-sonnet-5-5','claude-haiku-4-5'],endpoint:'https://gateway.example/v1',protocol:'messages'}]})); break;
      case 'CloudModelPreferencesUpdate': ok(scoped({updated:true})); break;
      case 'CloudAgentConnections': ok(scoped({connections:[
        {connectionId:'sub-claude',agent:'claude',method:'setup-token',state:'connected',accountLabel:'alice@example.invalid',expiresAt:null,version:1,errorCode:null},
        {connectionId:'sub-codex',agent:'codex',method:'device-code',state:'connected',accountLabel:'alice@example.invalid',expiresAt:null,version:1,errorCode:null},
        {connectionId:'conn-anthropic-me',agent:'claude',method:'api-key',state:'connected',accountLabel:'My Anthropic key',expiresAt:null,version:1,errorCode:null},
        {connectionId:'conn-openai-team',ownerScope:'workspace',agent:'codex',method:'api-key',state:'connected',accountLabel:'OpenAI team',expiresAt:null,version:1,errorCode:null},
        {connectionId:'conn-gw',ownerScope:'workspace',agent:'claude',method:'api-key',state:'connected',accountLabel:'Anthropic gateway',expiresAt:null,version:1,errorCode:null}]})); break;
      case 'CloudProjects': ok(scoped({projects:cloudProjects()})); break;
      case 'CloudGithubCatalog': ok(scoped(githubCatalog())); break;
      case 'CloudMachine': ok(scoped(machineReply())); break;
      case 'CloudMachineSave':
        if (params.scope==='personal') {
          if (params.expectedRevision!==personalMachine.revision) { write(socket,{id,err:'machine_revision_conflict'}); break; }
          personalMachine={revision:personalMachine.revision+1,instructions:params.recipe.instructions,skills:params.recipe.skills??[],createdAt:Date.now()};
        } else {
          if (!cloudEditor) { write(socket,{id,err:'forbidden'}); break; }
          if (params.expectedRevision!==machineVersions.at(-1).revision) { write(socket,{id,err:'machine_revision_conflict'}); break; }
          const restored=params.restoreRevision?machineVersions.find(v=>v.revision===params.restoreRevision):null;
          machineVersions.push({revision:machineVersions.at(-1).revision+1,createdAt:Date.now(),actor:'alice',restoredFrom:restored?.revision??null,recipe:restored?restored.recipe:params.recipe});
        }
        ok(scoped(machineReply())); break;
      case 'CloudProjectEnvironment': ok(scoped(environmentReply(params.projectId))); break;
      case 'CloudProjectEnvironmentSave': {
        if (!cloudEditor) { write(socket,{id,err:'forbidden'}); break; }
        const versions=environments.get(params.projectId)??[];
        if (params.expectedRevision!==(versions.at(-1)?.revision??0)) { write(socket,{id,err:'environment_revision_conflict'}); break; }
        versions.push({revision:(versions.at(-1)?.revision??0)+1,createdAt:Date.now(),source:'project',recipe:params.recipe});
        environments.set(params.projectId,versions);
        const reply=environmentReply(params.projectId);delete reply.history;ok(scoped(reply)); break;
      }
      case 'CloudProjectSecrets': ok(scoped(secretsReply(params.projectId))); break;
      case 'WatchWorkspaceContentAccess': accessWatchers.get(socket).set(id, organization); item({state:access.get(organization)??'available'}); break;
      case 'AuthStatus': item({user:null}); break;
      case 'WatchChats': item(process.env.ZUSE_FIXTURE_SHARED_CHAT&&organization==='team'?[{id:'chat-shared',title:'Fix flaky sign-in test',createdAt:Date.now()-600000,updatedAt:Date.now()-60000,deviceId:'device',archived:false}]:[]); break;
      case 'WatchDocMessages': {
        const member=(subject,membershipId,name,email)=>({kind:'messageSource',id:'source',source:{_tag:'member',subject,membershipId,name,email}});
        const t=Date.now()-300000;
        item({reset:[
          {id:'u1',role:'user',createdAt:t,deviceId:'runtime',status:'complete',parts:[{kind:'text',id:'t0',text:'The sign-in test fails about one run in five. Can you find why?'},member('bruno','admin','Bruno Silva','bruno@example.invalid')]},
          {id:'a1',role:'assistant',createdAt:t+20000,deviceId:'runtime',status:'complete',parts:[{kind:'text',id:'t1',text:'The test waits on a fixed 200 ms timeout before the session cookie is written. I replaced it with a wait for the cookie and the test passed 50 runs in a row.'}]},
          {id:'u2',role:'user',createdAt:t+60000,deviceId:'runtime',status:'complete',parts:[{kind:'text',id:'t2',text:'Nice, open a PR with that change.'},member('alice','owner','Alice','alice@example.invalid')]},
        ]}); break;
      }
      case 'WatchSessions': case 'WatchSpaces': case 'WatchDevices': item([]); break;
      case 'ListRepos': case 'ListHarnesses': ok([]); break;
      case 'ListAgentAccounts': ok({accounts:[],pending:[]}); break;
      case 'Plugins': {
        // A workspace snapshot lists workspace plugins and the member's personal ones.
        if(params.action&&params.action!=='list'){ ok({kind:'ok'}); break; }
        const workspace=organization?`organization:${organization}`:null;
        const personal='personal:alice';
        ok({kind:'snapshot',canManage:false,tenantId:workspace??personal,endpoint:'https://fixture.invalid/mcp',
          tenants:[{id:personal,kind:'personal',name:'Personal'},...(workspace?[{id:workspace,kind:'organization',name:organization==='team'?'Team':'Solo'}]:[])],
          catalog:[{id:'linear',name:'Linear',description:'Issues and projects',domain:'linear.app'},{id:'notion',name:'Notion',description:'Docs and wikis',domain:'notion.so'},{id:'github',name:'GitHub',description:'Code and pull requests',domain:'github.com'}],
          connections:workspace&&organization==='team'?[
            {id:'c-linear',pluginId:'linear',label:'My Linear',owner:'user',state:'connected',createdAt:Date.now()-86400000,enabled:true,tenantId:personal,canShare:true,canRemove:true},
            {id:'c-notion',pluginId:'notion',label:'Team Notion',owner:'organization',state:'connected',createdAt:Date.now()-172800000,enabled:true,signIn:'shared',sharedBy:{membershipId:'admin',name:'Bruno Silva'}},
            {id:'c-github',pluginId:'github',label:'Team GitHub',owner:'organization',state:'needs-auth',createdAt:Date.now()-259200000,enabled:true,signIn:'member',sharedBy:{membershipId:'membership-team',name:'Alice'},canUnshare:true},
          ]:[]});
        break;
      }
      default: ok({});
    }
  }
  const root=path.resolve(process.env.ZUSE_ACCEPTANCE_ASSETS??'dist/web');
  const server=http.createServer((request,response)=>{
    response.setHeader('Cross-Origin-Opener-Policy','same-origin');
    response.setHeader('Cross-Origin-Embedder-Policy','require-corp');
    response.setHeader('Cache-Control','no-store');
    if(request.method==='POST'&&request.url==='/__fixture/access') {
      let body='';request.on('data',chunk=>{body+=chunk;});request.on('end',()=>{
        const {state,organization:target=organization}=JSON.parse(body);access.set(target,state);
        for(const [peer,watchers] of accessWatchers) for(const [id,owner] of watchers) if(owner===target)write(peer,{id,item:{state}});
        response.end('{}');
      });return;
    }
    if(request.url==='/api/session/check'){response.end('{}');return;}
    if(request.method==='POST'&&request.url==='/__fixture/release-uploads'){
      for(const finish of pendingUploads.splice(0))finish();response.end('{}');return;
    }
    if(request.method==='POST'&&request.url.startsWith('/api/attachments?')){
      const origin=bindings.get(request.headers['x-zuse-profile']);
      if(!origin){response.statusCode=403;response.end();return;}
      const upload={origin,startedIn:organization,completed:false};uploads.push(upload);
      let bytes=0;
      request.on('data',chunk=>{bytes+=chunk.length;if(bytes>32*1024*1024)request.destroy();});
      request.on('end',()=>pendingUploads.push(()=>{
        upload.completed=true;upload.completedIn=organization;
        response.setHeader('Content-Type','application/json');
        response.end(JSON.stringify({path:`/fixture/${origin}/uploaded-note.txt`,bytes,mime:'text/plain'}));
      }));return;
    }
    if(request.url==='/__fixture') {response.setHeader('Content-Type','application/json');response.end(JSON.stringify({organization,workspaces,invitations,requests,uploads,access:Object.fromEntries(access)}));return;}
    const relative=decodeURIComponent(new URL(request.url,'http://fixture.invalid').pathname);
    const file=path.resolve(root,relative==='/'?'index.html':`.${relative}`);
    if(!file.startsWith(root+path.sep)||!fs.existsSync(file)||!fs.statSync(file).isFile()){response.statusCode=404;response.end();return;}
    response.setHeader('Content-Type',file.endsWith('.wasm')?'application/wasm':file.endsWith('.js')?'text/javascript':file.endsWith('.html')?'text/html':'application/octet-stream');
    fs.createReadStream(file).pipe(response);
  });
  server.on('upgrade',(request,socket)=>{
    sockets.add(socket);accounts.set(socket,new Set());accessWatchers.set(socket,new Map());
    socket.on('close',()=>{sockets.delete(socket);accounts.delete(socket);accessWatchers.delete(socket);});
    const accept=crypto.createHash('sha1').update(request.headers['sec-websocket-key']+'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
    socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    let buffered=Buffer.alloc(0);
    socket.on('data',data=>{
      buffered=Buffer.concat([buffered,data]);
      while(buffered.length>=2){
        const opcode=buffered[0]&15,masked=Boolean(buffered[1]&128);let size=buffered[1]&127,offset=2;
        if(size===126){if(buffered.length<4)return;size=buffered.readUInt16BE(2);offset=4;}
        if(size===127||size>65535||!masked){socket.destroy();return;}
        if(buffered.length<offset+4+size)return;
        const mask=buffered.subarray(offset,offset+4),body=Buffer.from(buffered.subarray(offset+4,offset+4+size));
        buffered=buffered.subarray(offset+4+size);
        for(let n=0;n<body.length;n++)body[n]^=mask[n%4];
        if(opcode===8){socket.end();return;}
        if(opcode===9){socket.write(Buffer.concat([Buffer.from([0x8a,body.length]),body]));continue;}
        if(opcode!==1)continue;
        try{receive(socket,JSON.parse(body.toString()));}catch{socket.destroy();return;}
      }
    });
  });
  await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
  process.send({url:`http://127.0.0.1:${server.address().port}`});
  process.on('disconnect',()=>process.exit(0));
  process.on('message',()=>{for(const socket of sockets)socket.destroy();server.closeAllConnections();server.close(()=>process.exit(0));});
}

if(process.argv[2]==='--serve')await serve();
export async function workspaceServer(){
  const child=fork(fileURLToPath(import.meta.url),['--serve'],{stdio:['ignore','ignore','inherit','ipc'],execArgv:[]});
  const url=await new Promise((resolve,reject)=>{
    const timeout=setTimeout(()=>{child.kill();reject(new Error('Workspace fixture startup timed out'));},10000);
    child.once('error',reject);child.once('message',value=>{clearTimeout(timeout);resolve(value.url);});
  });
  return {url,inspect:()=>fetch(url+'/__fixture').then(response=>response.json()),releaseUploads:()=>fetch(url+'/__fixture/release-uploads',{method:'POST'}),setAccess:state=>fetch(url+'/__fixture/access',{method:'POST',body:JSON.stringify({state})}),close:()=>new Promise(resolve=>{if(child.exitCode!==null){resolve();return;}child.once('exit',resolve);child.send('close');})};
}
