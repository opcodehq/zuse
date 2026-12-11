// Staged attachments survive a reload, and the stored copies never go stale.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { buildApp, openBrowser, repo, startEngine } from './harness.mjs';
import { agentPath, writeComposerAgent } from './composer-fixture.mjs';

const scratch = mkdtempSync(join(repo, 'tmp', 'attachment-reload-'));
const home = join(scratch, 'home');
mkdirSync(home);
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const first = join(scratch, 'first.png');
const second = join(scratch, 'second.png');
writeFileSync(first, png);
writeFileSync(second, png);
const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets, env: { HOME: home } });
writeComposerAgent(agentPath(engine.root));
const page = await openBrowser(engine.url, { width: 1280, height: 820 });
const E = expression => page.eval(expression);
const DB = 'zuse.web.composer.attachments.v1';
// Run `work(store)` on the page's attachment store; `work` returns a request.
const records = () => E(`new Promise((resolve, reject) => {
  const open = indexedDB.open(${JSON.stringify(DB)}, 1);
  open.onerror = () => reject(open.error);
  open.onsuccess = () => {
    const request = open.result.transaction('attachments').objectStore('attachments').getAll();
    request.onsuccess = () => { open.result.close(); resolve(request.result.map(r => ({ id: r.id, key: r.key, name: r.name, savedAt: r.savedAt, path: r.path }))); };
  };
})`);
const backdate = (id, days) => E(`new Promise((resolve, reject) => {
  const open = indexedDB.open(${JSON.stringify(DB)}, 1);
  open.onsuccess = () => {
    const tx = open.result.transaction('attachments', 'readwrite');
    const store = tx.objectStore('attachments');
    const get = store.get(${JSON.stringify(id)});
    get.onsuccess = () => store.put({ ...get.result, savedAt: Date.now() - ${days} * 24 * 3600 * 1000 });
    tx.oncomplete = () => { open.result.close(); resolve(true); };
    tx.onerror = () => reject(tx.error);
  };
})`);
const setFiles = async files => {
  const doc = await page.call('DOM.getDocument', {});
  const input = await page.call('DOM.querySelector', { nodeId: doc.result.root.nodeId, selector: '.cmp-root input[type=file]' });
  await page.call('DOM.setFileInputFiles', { nodeId: input.result.nodeId, files });
};
const ready = count => page.waitFor(`document.querySelectorAll('.cmp-thumb[data-state=ready]').length === ${count}`);
// Counts the upload chunks the page sends, so a file the engine already holds is seen not to upload again.
await page.call('Page.addScriptToEvaluateOnNewDocument', { source: `(() => { window.__chunks = 0; const send = WebSocket.prototype.send; WebSocket.prototype.send = function(data) { if (typeof data === 'string' && data.includes('"UploadChunk"')) window.__chunks++; return send.call(this, data); }; })();` });
await page.call('Page.reload', { ignoreCache: true });
const reload = async () => {
  await page.call('Page.reload', { ignoreCache: true });
  await page.waitFor(`window.__zuse?.state.connection.kind === 'connected' && window.__zuse.state.workspaceSynced`);
};
try {
  await page.waitFor(`window.__zuse?.state.connection.kind === 'connected' && window.__zuse.state.workspaceSynced`);
  await page.press('.cmp-onboarding .cmp-link');
  await page.waitFor(`document.querySelector('.cmp-heading')?.textContent === 'What should we build today?'`);

  // A staged file is stored, and it comes back after a reload with the draft text.
  await page.press('.cmp-input');
  await page.type('Look at this.');
  await setFiles([first]);
  await ready(1);
  await page.waitFor(`document.querySelector('.cmp-input').value === 'Look at this.'`);
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.deepEqual((await records()).map(r => [r.key, r.name]), [['', 'first.png']]);
  await reload();
  await page.waitFor(`document.querySelector('.cmp-input')?.value === 'Look at this.'`);
  await ready(1);
  assert.ok(await E(`document.querySelector('.cmp-thumb')?.title === 'first.png'`), 'the restored thumbnail shows the file name');
  const [restored] = await records();
  assert.equal(restored.name, 'first.png', 'the same record is kept after a reload');
  assert.ok(restored.path, 'the stored record knows where the engine keeps the file');
  assert.equal(await E(`window.__chunks`), 0, 'a file the engine holds is not uploaded again');

  // A reload does not renew the expiry.
  await backdate(restored.id, 3);
  const before = (await records())[0].savedAt;
  await reload();
  await ready(1);
  assert.equal((await records())[0].savedAt, before, 'a restored file keeps its first save time');

  // Staging a file removes the expired records.
  await backdate(restored.id, 8);
  await setFiles([second]);
  await ready(2);
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.deepEqual((await records()).map(r => r.name), ['second.png'], 'the expired record is deleted');

  // Remove deletes the record.
  await page.press('button[aria-label="Remove second.png"]');
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.deepEqual(await records(), []);
  await reload();
  assert.equal(await E(`document.querySelectorAll('.cmp-thumb').length`), 0, 'a removed file does not return');

  // Send deletes the record, so a reload cannot bring a sent file back.
  await page.waitFor(`document.querySelector('.cmp-input') !== null`);
  await setFiles([first]);
  await ready(1);
  await page.press('.cmp-input');
  await page.key('Enter', 'Enter', 13);
  await page.waitFor(`document.querySelector('.t-attachments') !== null`, 30000);
  assert.deepEqual(await records(), []);
  await reload();
  assert.equal(await E(`document.querySelectorAll('.cmp-thumb').length`), 0, 'a sent file does not return');

  // A chat that is deleted takes its staged files with it, even when it was not open.
  await page.waitFor(`!!window.__zuse?.view.selectedChatId && window.__zuse.state.workspaceSynced`);
  const chat = await E(`window.__zuse.view.selectedChatId`);
  await page.waitFor(`document.querySelector('.cmp-input') !== null`);
  await setFiles([second]);
  await ready(1);
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.deepEqual((await records()).map(r => r.key), [chat]);
  await E(`(() => { [...document.querySelectorAll('button, [role=button], a')].find(e => e.innerText.trim() === 'New thread').click(); return true; })()`);
  await page.waitFor(`window.__zuse.view.selectedChatId === null`);
  await engine.rpc('Mutate', { op: 'deleteChat', chatId: chat });
  await page.waitFor(`!window.__zuse.state.chats[${JSON.stringify(chat)}]`);
  await new Promise(resolve => setTimeout(resolve, 400));
  assert.deepEqual(await records(), [], 'the deleted chat leaves no stored file');
  console.log('Attachments survive a reload without a new upload, expire, and are deleted on remove, send and chat delete: passed');
} finally {
  await page.close(); await engine.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
