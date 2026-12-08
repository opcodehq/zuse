import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { openBrowser } from './harness.mjs';
const root = new URL('..', import.meta.url).pathname;
const server = await createServer({root, configFile:`${root}/vite.config.ts`, server:{host:'127.0.0.1',port:0,hmr:{overlay:false},watch:{usePolling:true,interval:2000}}});
await server.listen();
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`);
  await page.waitFor('!!window.parity');
  await page.eval(`parity.workspace(); parity.newChatPicker(); parity.pickerAccounts([
    {id:'aaaaaaaaaaaaaaaa',harness:'codex',email:'personal@example.test',active:true,switchable:true},
    {id:'bbbbbbbbbbbbbbbb',harness:'codex',email:'work@example.test',active:false,switchable:true}
  ])`);
  const browse = async email => {
    await page.waitFor("document.querySelectorAll('.cmp-models-rail .cmp-account-badge').length === 2");
    await page.eval(`[...document.querySelectorAll('.cmp-rail-tab')].find(tab=>tab.title.includes(${JSON.stringify(email)})).click()`);
    await page.waitFor("document.querySelectorAll('.cmp-model-row').length === 2");
  };
  const pickModel = async () => {
    await page.eval("[...document.querySelectorAll('.cmp-model-row')].find(r=>r.textContent.includes('GPT-5.3 Codex')).click()");
  };
  await page.click('.cmp-model');
  await browse('work@example.test');
  assert.equal(await page.eval("[...document.querySelectorAll('.cmp-model-row')].some(row=>row.textContent.includes('@'))"), false, 'model rows do not repeat account emails');
  assert.equal(await page.eval('parity.pickerState().resolved.options.zuseAgentAccount ?? null'), null, 'browsing an account does not change chat configuration');
  await pickModel();
  await page.waitFor("parity.pickerState().resolved.options.zuseAgentAccount === 'bbbbbbbbbbbbbbbb'");
  await page.waitFor("document.querySelector('.cmp-model .cmp-account-badge')?.textContent === 'W'");
  await page.eval("parity.pickerChat('account-a')");
  await page.click('.cmp-model');
  await browse('personal@example.test');
  await pickModel();
  await page.waitFor("parity.pickerState().resolved.options.zuseAgentAccount === 'aaaaaaaaaaaaaaaa'");
  await page.eval("parity.pickerChat('account-b')");
  await page.click('.cmp-model');
  await browse('work@example.test');
  await page.key('Enter');
  await page.waitFor("parity.pickerState().resolved.options.zuseAgentAccount === 'bbbbbbbbbbbbbbbb'");
  await page.eval("parity.pickerChat('account-a')");
  await page.waitFor("document.querySelector('.cmp-model .cmp-account-badge')?.textContent === 'P'");
  assert.equal(await page.eval('parity.pickerState().resolved.options.zuseAgentAccount'), 'aaaaaaaaaaaaaaaa');
  await page.click('.cmp-model');
  await browse('personal@example.test');
  await page.eval("[...document.querySelectorAll('.cmp-rail-tab')].find(tab=>tab.title.includes('personal@example.test')).focus()");
  await page.key('F2','F2',113);
  await page.waitFor("document.activeElement?.getAttribute('aria-label') === 'Account label'");
  await page.key('a','KeyA',65,2);await page.type('ME');
  await page.click('.cmp-account-editor button[type=submit]');
  await page.waitFor("[...document.querySelectorAll('.cmp-models-rail .cmp-account-badge')].some(badge=>badge.textContent==='ME')");
  assert.equal(await page.eval('parity.pickerState().resolved.options.zuseAgentAccount'), 'aaaaaaaaaaaaaaaa');
  console.log('PASS sidebar account labels, label editing, and badges, one model list per account, keyboard picks, and independent chat selections');
} finally { await page?.close(); await server.close(); }
