import assert from 'node:assert/strict';
import { createServer } from 'vite';
import { openBrowser } from './harness.mjs';
const root = new URL('..', import.meta.url).pathname;
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: '127.0.0.1', port: 0, hmr: { overlay: false } } });
await server.listen();
let page;
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`);
  await page.waitFor('!!window.parity');
  await page.eval(`(async () => {
    const data = await import('/src/core/store.ts');
    const view = await import('/src/core/view.ts');
    const panels = await import('/src/features/workspace/store.ts');
    const usage = await import('/src/features/settings/usage/ScopedUsage.tsx');
    const chat = id => ({ id, deviceId: 'local', archived: false, createdAt: '2026-12-01T00:00:00Z' });
    data.setState(draft => { draft.chats = { root: chat('root'), sibling: { ...chat('sibling'), threadId: 'root' }, other: chat('other') }; });
    window.threadTest = { ...view, ...panels, ...usage };
    view.openChat('root');
  })()`);
  await page.waitFor("threadTest.view.selectedChatId === 'root'");
  await page.eval("threadTest.openPanel('files'); threadTest.openPanel('browser'); threadTest.openPanel('terminal'); threadTest.setWorkspace(draft => { draft.sessionInfoOpen = true; })");
  await page.waitFor("threadTest.view.rightPanel === 'browser'");
  await page.eval("threadTest.openChat('sibling')");
  await page.waitFor("threadTest.view.selectedChatId === 'sibling'");
  assert.equal(await page.eval('threadTest.view.rightPanel'), 'browser');
  assert.equal(await page.eval('threadTest.workspace.sessionInfoOpen'), true);
  assert.equal(await page.eval('threadTest.workspace.bottomTerminalOpen'), true);
  assert.deepEqual(await page.eval('[...threadTest.workspace.tabs]'), ['files', 'browser']);
  assert.deepEqual(await page.eval("threadTest.conversationUsage('sibling', 'local')"), { threadId: 'root', targetDeviceId: 'local' });
  assert.deepEqual(await page.eval("threadTest.conversationUsage('sibling', 'cloud:machine')"), { cloud: true, machineId: 'machine' });
  await page.eval("threadTest.openChat('other')");
  await page.waitFor('threadTest.view.rightPanel === null');
  assert.deepEqual(await page.eval('[...threadTest.workspace.tabs]'), []);
  assert.equal(await page.eval('threadTest.workspace.sessionInfoOpen'), false);
  assert.equal(await page.eval('threadTest.workspace.bottomTerminalOpen'), false);
  await page.eval("threadTest.openPanel('browser')");
  await page.waitFor("threadTest.view.rightPanel === 'browser'");
  await page.eval("threadTest.openChat('root')");
  await page.waitFor("threadTest.view.rightPanel === 'browser'");
  assert.deepEqual(await page.eval('[...threadTest.workspace.tabs]'), ['files', 'browser']);
  assert.equal(await page.eval('threadTest.workspace.bottomTerminalOpen'), true);
  // A link can navigate and open a panel in the same event.
  await page.eval("threadTest.openChat('other'); threadTest.openPanel('git')");
  await page.waitFor("threadTest.view.selectedChatId === 'other' && threadTest.view.rightPanel === 'git'");
  await page.eval("threadTest.openChat('root')");
  await page.waitFor("threadTest.view.rightPanel === 'browser'");
  await page.eval("threadTest.openChat('other')");
  await page.waitFor("threadTest.view.rightPanel === 'git'");
  console.log('PASS thread tabs share panel state and cost scope; different threads restore independent layouts');
} finally {
  await page?.close();
  await server.close();
}
