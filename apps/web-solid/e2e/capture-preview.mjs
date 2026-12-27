import { createServer } from 'vite';
import { openBrowser } from './harness.mjs';
import { mkdirSync, writeFileSync } from 'node:fs';
const root = new URL('..', import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL('../../../artifacts/web-preview', import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel:'error', server: { host:'127.0.0.1', port:0, hmr:false, watch:null } });
await server.listen();
let page;
try {
 page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, { width:1280, height:820 });
 await page.waitFor('!!window.parity');
 await page.eval(`(async () => { await import('/src/shell/shell.css'); await import('/src/shell/theme.ts'); document.documentElement.dataset.theme = 'dark'; document.querySelector('#root > span')?.remove(); })()`);
 await page.eval('parity.workspace()');
 await page.waitFor("!!document.querySelector('.app') && !!document.querySelector('.cmp-model')");
 await page.waitFor("!!document.querySelector('.ws-agent-row')");
 await page.screenshot(`${out}/workspace.png`);
 await page.screenshot(`${out}/agents.png`);
 await page.click('.cmp-model');
 await page.waitFor("!!document.querySelector('.cmp-models')");
 await page.waitFor("document.querySelectorAll('.cmp-model-row').length > 0");
 await page.screenshot(`${out}/model-picker.png`);
 const opus = await page.eval("(() => { const row=[...document.querySelectorAll('.cmp-model-row')].find(row=>row.textContent.includes('Opus 4.6')); const box=row.getBoundingClientRect(); return {x:box.x+box.width/2,y:box.y+box.height/2}; })()");
 await page.call('Input.dispatchMouseEvent',{type:'mouseMoved',...opus});
 await page.waitFor("document.querySelector('.cmp-detail-header')?.textContent.includes('Opus 4.6')");
 await page.screenshot(`${out}/model-picker-context.png`);
 const cardClip = await page.eval("(() => { const box=document.querySelector('.cmp-model-detail').getBoundingClientRect(); return {x:box.x-8,y:box.y-8,width:box.width+16,height:box.height+16,scale:1}; })()");
 const cardImage = await page.call('Page.captureScreenshot',{format:'png',clip:cardClip});
 writeFileSync(`${out}/reasoning-card.png`,Buffer.from(cardImage.result.data,'base64'));
 await page.click('.cmp-model');
 await page.waitFor("!document.querySelector('.cmp-models')");
 await page.eval(`(async () => { const {setInternsEnabled} = await import('/src/core/experiments.ts'); setInternsEnabled(true); parity.intern(); })()`);
 const strip = label => page.click(`.zp-tabs [aria-label="${label}"]`);
 const gone = selector => page.waitFor(`!document.querySelector('${selector}')`);
 await page.waitFor("!!document.querySelector('.zp-tabs')");
 await strip('Work');
 await page.waitFor("document.querySelectorAll('.zp-work .zp-line').length === 2 && !document.querySelector('.app-right')");
 await page.screenshot(`${out}/intern-work.png`);
 await strip('Overview');
 await page.waitFor("!!document.querySelector('.zp-ov-section[data-section=\"Work\"]')");
 await page.screenshot(`${out}/intern-overview.png`);

 // The Intern's name folds the panel away and brings it back.
 await page.click('.zp-context-name');
 await gone('.zp-inspector');
 await page.click('.zp-context-name');
 await page.waitFor("!!document.querySelector('.zp-inspector')");
 // The seam resizes the panel from the keyboard too.
 const width = "document.querySelector('.zp-inspector').getBoundingClientRect().width";
 const before = await page.eval(width);
 await page.eval("(() => { const seam=document.querySelector('[aria-label=\"Resize Intern panel\"]'); seam.focus(); seam.dispatchEvent(new KeyboardEvent('keydown',{key:'ArrowLeft',bubbles:true})); })()");
 await page.waitFor(`${width} > ${before}`);

 // Right-click on the sidebar row offers what desktop does.
 const row = await page.eval("(() => { const box=document.querySelector('.zp-sidebar .zp-row').getBoundingClientRect(); return {x:box.x+box.width/2,y:box.y+box.height/2}; })()");
 for (const type of ['mousePressed','mouseReleased']) await page.call('Input.dispatchMouseEvent',{type,...row,button:'right',clickCount:1});
 await page.waitFor("[...document.querySelectorAll('[role=menuitem]')].map(item => item.textContent.trim()).join() === 'New thread,Settings,Archive with threads,Delete…'");
 await page.screenshot(`${out}/intern-menu.png`);
 await page.eval("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))");
 await gone('[role=menuitem]');

 await strip('Work');
 await page.click('.zp-work [data-issue="picker"]');
 await page.waitFor("!!document.querySelector('.zp-issue-page')");
 await page.eval("[...document.querySelectorAll('.zp-issue-page button')].find(b => b.textContent.trim() === 'Details' && b.getAttribute('aria-expanded') === 'false')?.click()");
 await page.waitFor("document.querySelector('.zp-issue-page')?.textContent.includes('Done when')");
 await page.screenshot(`${out}/intern-issue-detail.png`);
 await page.click('[aria-label="Close ZAP-12"]');

 // Its settings open inside the panel; Edit closes them again.
 await page.eval('parity.configureIntern()');
 await page.waitFor("!!document.querySelector('.zp-inspector [aria-label=\"Edit Intern\"][aria-pressed=\"true\"]')");
 await page.screenshot(`${out}/intern-settings.png`);
 await page.click('[aria-label="Edit Intern"]');
 await page.waitFor("!!document.querySelector('[aria-label=\"Edit Intern\"][aria-pressed=\"false\"]')");

 // A new Intern is a dialog over whatever is open.
 await page.click('[aria-label="New Intern"]');
 await page.waitFor("document.activeElement?.getAttribute('aria-label') === 'Name' && !!document.querySelector('.zp-conversation')");
 await page.screenshot(`${out}/intern-new.png`);
 await page.eval("document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true}))");
 await gone('[role=dialog]');

 await page.call('Emulation.setDeviceMetricsOverride',{width:720,height:900,deviceScaleFactor:1,mobile:false});
 await page.waitFor("getComputedStyle(document.querySelector('.zp-conversation')).display === 'none'");
 await page.screenshot(`${out}/intern-narrow.png`);
 // A queued thread opens as a tab beside the conversation, never instead of it.
 await page.eval('parity.queued(); parity.openQueued()');
 await page.waitFor("document.querySelector('.zp-inspector .zp-thread-placeholder')?.textContent.includes('Queued · 2')");
 await page.screenshot(`${out}/intern-queued.png`);
 await page.click('[aria-label="Back to conversation"]');
 await gone('.zp-inspector');
 await page.waitFor("getComputedStyle(document.querySelector('.zp-conversation')).display !== 'none'");
 console.log(out);
} catch (error) {
 await page?.screenshot(`${out}/failed.png`).catch(() => {});
 throw error;
} finally { await page?.close(); await server.close(); }
