// Real browser components with deterministic local/cloud PR data. No GitHub calls.
// Run: ZUSE_CHROME=/path/to/chromium bun e2e/pull-request-picker.mjs
import { createServer } from "vite";
import { openBrowser } from "./harness.mjs";
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from "node:os";
import { join } from "node:path";
const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PR_PREVIEW_OUT ?? mkdtempSync(join(tmpdir(), "zuse-pr-picker-"));
mkdirSync(out,{recursive:true});
const server=await createServer({root,configFile:`${root}/vite.config.ts`,server:{host:'127.0.0.1',port:0}});
await server.listen();
let page;
try {
 page=await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`,{width:1440,height:900,args:["--blink-settings=primaryHoverType=2,availableHoverTypes=2,primaryPointerType=4,availablePointerTypes=4"]});
 await page.waitFor('!!window.parity');
 await page.eval(`(async()=>{
 const {setState}=await import('/src/core/store.ts');
 const {setWorkspace,openPanel}=await import('/src/features/workspace/store.ts');
 const {setView}=await import('/src/core/view.ts');
 const {flush}=await import('/node_modules/.vite/deps/solid-js.js');
 parity.workspace(); parity.panel('pullRequest'); parity.theme('dark');
 document.querySelector('#root > span')?.remove();
 setView(d=>{d.preferences.rightPanelWidth=560;d.preferences.sidebarWidth=310;});
 const prs=[
 {number:412,title:'Redesign model picker',additions:800,deletions:100,state:'open'},
 {number:418,title:'Improve keyboard navigation',additions:94,deletions:18,state:'open',draft:true},
 {number:421,title:'Fix model search focus',additions:36,deletions:7,state:'merged'}
 ];
 window.seedPrPreview=(cloud=false)=>{
 const device=cloud?'cloud:preview-workspace':'remote';
 setState(d=>{
 d.localDeviceId=device;
 d.spaces.project={...d.spaces.project,name:cloud?'Cloud workspace':'zuse',deviceId:device};
 d.chats.parent={...d.chats.parent,deviceId:device,title:cloud?'Model picker · cloud':'Redesign model picker',branch:'redesign-model-picker'};
 });
 setWorkspace(d=>{
 d.changeRequests={};
 d.ownedPullRequests=prs.map(p=>({chatKey:'chat:parent',repository:'opcodehq/zuse',url:'https://github.com/opcodehq/zuse/pull/'+p.number,title:p.title,number:p.number,state:p.state,draft:!!p.draft,claimedBy:'created',claimedAt:p.number,...(cloud?{workspaceId:'preview-workspace'}:{})}));
 d.linkedPrMetadata=Object.fromEntries(prs.map(p=>['https://github.com/opcodehq/zuse/pull/'+p.number,{...p,url:'https://github.com/opcodehq/zuse/pull/'+p.number}]));
 });
 flush();
 };
 seedPrPreview(false);
 openPanel('pullRequest');flush();
 })()`);
 await page.waitFor("document.querySelectorAll('.ws-pr-list .ws-pr-row').length===3 && document.querySelector('.sb-diff')?.textContent.includes('930')");
 const headerless = await page.eval("!document.querySelector('.ws-linked-pr-header') && [...document.querySelectorAll('.ws-linked-pr-row')].every(row => row.getBoundingClientRect().height === 36)");
 if(!headerless)throw new Error('PR list must have single-line rows and no extra header');
 await page.screenshot(`${out}/local-linked-prs.png`);
 const crop=await page.call('Page.captureScreenshot',{format:'png',clip:{x:875,y:0,width:565,height:340,scale:1}});
 writeFileSync(`${out}/pr-list-detail.png`,Buffer.from(crop.result.data,'base64'));
 await page.eval('seedPrPreview(true); parity.panel("pullRequest")');
 await page.waitFor("document.querySelectorAll('.ws-pr-list .ws-pr-row').length===3");
 await page.screenshot(`${out}/cloud-linked-prs.png`);
 await page.press('.ws-strip-add');
 await page.waitFor("!!document.querySelector('.ws-add-menu-row')");
 await page.screenshot(`${out}/plus-menu.png`);
 await page.eval(`(()=>{const entry=[...document.querySelectorAll('.ws-add-menu-row')].find(el=>el.textContent.includes('Pull requests'));if(!entry)throw new Error('Missing Pull requests entry');entry.click()})()`);
 await page.waitFor("document.querySelectorAll('.ws-pr-picker-row').length===3");
 const searchFocusVisible = await page.eval("(() => { const input=document.querySelector('.ws-pr-picker-search'); return document.activeElement===input && getComputedStyle(input).boxShadow!=='none'; })()");
 if(!searchFocusVisible) throw new Error('PR search must have a visible keyboard focus indicator');
 await page.screenshot(`${out}/picker.png`);
 const pickerClip=await page.eval(`(()=>{const r=document.querySelector('.ws-add-menu').getBoundingClientRect();return {x:r.x-4,y:r.y-4,width:r.width+8,height:r.height+8,scale:1}})()`);
 const pickerImage=await page.call('Page.captureScreenshot',{format:'png',clip:pickerClip});
 writeFileSync(`${out}/picker-detail.png`,Buffer.from(pickerImage.result.data,'base64'));
 await page.click('.ws-pr-picker-search');
 await page.type('418');
 await page.waitFor("document.querySelectorAll('.ws-pr-picker-row').length===1");
 await page.key('ArrowDown', 'ArrowDown', 40);
 await page.key('Enter');
 await page.waitFor("!document.querySelector('.ws-add-menu') && !document.querySelector('.ws-pr-list')");
 const chosen=await page.eval(`(async()=>{const {workspace}=await import('/src/features/workspace/store.ts');return workspace.pullRequestFocus.parent})()`);
 if(!chosen?.endsWith('/418'))throw new Error('Picker did not open the chosen PR: '+chosen);
 await page.eval(`(async()=>{const {openPullRequest}=await import('/src/features/workspace/store.ts');openPullRequest('parent','https://github.com/opcodehq/zuse/pull/412')})()`);
 await page.waitFor("!document.querySelector('.ws-pr-list') && !document.querySelector('.ws-linked-pr-header')");
 if(page.errors.length) throw new Error(page.errors.join('\n'));
 const direct=await page.eval(`(async()=>{const {workspace}=await import('/src/features/workspace/store.ts');return workspace.pullRequestFocus.parent})()`);
 if(!direct?.endsWith('/412'))throw new Error('Direct PR links must override the previous selection');
 console.log(JSON.stringify({out,chosen,direct,errors:page.errors}));
} catch(error) {
 if (page) {
   try {
     console.log('failed state',await page.eval('({active:document.activeElement?.outerHTML,menu:!!document.querySelector(".ws-add-menu"),list:!!document.querySelector(".ws-pr-list")})'));
     await page.screenshot(`${out}/failed.png`);
   } catch (diagnosticError) { console.warn('Could not capture failure diagnostics', diagnosticError); }
 }
 throw error;
} finally {await page?.close();await server.close();}
