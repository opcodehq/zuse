import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { createServer } from "vite";
import { openBrowser } from "../harness.mjs";

const root = new URL("../..", import.meta.url).pathname;
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, server: { host: "127.0.0.1", port: 0, hmr: { overlay: false } } });
await server.listen();
let page;
const shots = process.env.ZUSE_SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
try {
  const url = `http://127.0.0.1:${server.httpServer.address().port}/e2e/transcript/fixture.html`;
  page = await openBrowser(url, { width: 1200, height: 900 });
  await page.waitFor("!!window.__fixture");
  await page.eval(`(async () => {
    const { render } = await import('/node_modules/@solidjs/web/dist/web.js');
    const { Composer } = await import('/src/features/composer/Composer.tsx');
    const host = document.createElement('div'); document.querySelector('.app-chat').append(host);
    render(Composer, host);
  })()`);
  await page.eval("__fixture.seed(80)");
  await page.waitFor("document.querySelectorAll('.t-row .md p').length > 1");
  await page.waitFor("!!document.querySelector('.cmp-input')");
  const select = async selector => {
    const quote = await page.eval(`(() => {
      const p = document.querySelector(${JSON.stringify(selector)});
      p.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }));
      const range = document.createRange(); range.selectNodeContents(p);
      window.getSelection().removeAllRanges(); window.getSelection().addRange(range);
      window.selectedEntry = p.closest('[data-entry]').dataset.entry;
      window.dispatchEvent(new PointerEvent('pointerup'));
      return range.toString();
    })()`);
    await page.waitFor("!!document.querySelector('.t-annotate-trigger')");
    return quote;
  };
  const quote = await select('.t-row:last-child .md p');
  const geometry = await page.eval(`(() => {
    const selection = getSelection().getRangeAt(0).getBoundingClientRect();
    const popup = document.querySelector('.t-annotation-popover').getBoundingClientRect();
    return { selectionTop: selection.top, popupBottom: popup.bottom };
  })()`);
  assert.ok(geometry.popupBottom < geometry.selectionTop, "selection toolbar appears above selected text");

  // Exercise the OS/browser copy command, not a Copy button or async writeText.
  const origin = new URL(url).origin;
  await page.call('Browser.grantPermissions', { origin, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'] });
  await page.call('Input.dispatchKeyEvent', { type: 'keyDown', key: 'c', code: 'KeyC', modifiers: 4, commands: ['copy'] });
  await page.call('Input.dispatchKeyEvent', { type: 'keyUp', key: 'c', code: 'KeyC', modifiers: 4 });
  assert.equal(await page.eval('navigator.clipboard.readText()'), quote, 'Cmd+C copies selected rendered text through native clipboard event');
  await page.eval("document.querySelector('.t-scroller').scrollTop = 0");
  await page.waitFor("document.querySelector('.t-scroller').scrollTop === 0");
  assert.equal(await page.eval("!!document.querySelector('[data-entry=\"' + selectedEntry + '\"]')"), true);
  assert.equal(await page.eval("window.getSelection().toString()"), quote);
  await page.eval("document.querySelector('.t-scroller').scrollTop = document.querySelector('.t-scroller').scrollHeight");
  await page.waitFor("getComputedStyle(document.querySelector('.t-annotation-popover')).visibility === 'visible'");
  await page.click('.t-annotate-trigger');
  await page.waitFor("document.activeElement === document.querySelector('.t-annotation-popover textarea')");
  assert.equal(await page.eval("document.querySelector('.t-annotation-popover blockquote, .t-annotation-popover label, .t-annotation-title')"), null);
  assert.equal(await page.eval("getComputedStyle(document.querySelector('.t-annotation-popover textarea')).outlineStyle"), "none");
  await page.type("Check this behavior before release");
  await page.click('.t-annotation-add');
  await page.waitFor("document.querySelectorAll('.cmp-annotation').length === 1");
  assert.equal(await page.eval("document.querySelector('.cmp-annotation').title"), `${quote}\n\nCheck this behavior before release`);
  const badge = await page.eval(`(() => {
    const badge = document.querySelector('.cmp-annotation');
    const card = document.querySelector('.cmp-card');
    return { inTray: !!badge.closest(".cmp-tray"), outside: !card.contains(badge), above: badge.getBoundingClientRect().bottom <= card.getBoundingClientRect().top, height: badge.offsetHeight };
  })()`);
  assert.deepEqual(badge, { inTray: true, outside: true, above: true, height: 26 });
  await page.waitFor("document.activeElement === document.querySelector('.cmp-input')");
  await page.type('Keep my existing draft');
  await page.key('a', 'KeyA', 65, 2);
  await page.key('c', 'KeyC', 67, 2);
  assert.equal(await page.eval('navigator.clipboard.readText()'), 'Keep my existing draft', 'keyboard copy in composer uses the input selection');
  const prompt = await page.eval(`(async () => {
    const { canonicalText } = await import('/src/features/composer/completion.ts');
    const { draftFor } = await import('/src/features/composer/drafts.ts');
    return canonicalText(draftFor('fixture-chat'));
  })()`);
  assert.ok(prompt.includes(quote) && prompt.includes('Check this behavior before release') && prompt.endsWith('Keep my existing draft'));
  await page.eval("window.dispatchEvent(new Event('pagehide'))");
  await page.goto(url);
  await page.waitFor("!!window.__fixture");
  assert.equal(await page.eval(`(async () => {
    const { draftFor } = await import('/src/features/composer/drafts.ts');
    return draftFor('fixture-chat').annotations.length;
  })()`), 1, 'composer annotations survive reload with the draft');

  await page.eval("__fixture.seed(2); window.streaming = __fixture.stream({ tokens: 160, batch: 2, intervalMs: 10 }); true");
  await page.waitFor("document.querySelector('.md-live p')?.textContent.length > 25");
  const liveQuote = await select('.md-live p');
  await page.click('.t-annotate-trigger');
  await page.waitFor("document.activeElement === document.querySelector('.t-annotation-popover textarea')");
  await page.press('.t-annotation-popover textarea');
  await page.type('Keep the selected passage stable');
  await page.eval("window.streaming");
  assert.equal(await page.eval("[...CSS.highlights.get('chat-annotation')][0].toString().trim()"), liveQuote.trim(), 'clicking into the note retains the selected passage while streaming completes');
  await page.key('Escape', 'Escape', 27);
  await page.eval("window.getSelection().removeAllRanges()");
  await page.waitFor("document.querySelector('.t-row:last-child .md').textContent.length > 500");

  // Capture the complete app with sample conversation data, using its real theme and composer.
  if (shots) {
    await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`);
    await page.waitFor('!!window.parity');
    await page.eval("parity.page({kind:'chat'}); parity.theme('dark')");
    await page.eval(String.raw`(async () => {
      const { setState } = await import('/src/core/store.ts');
      const { setView } = await import('/src/core/view.ts');
      const { setDraft } = await import('/src/features/composer/drafts.ts');
      setView(d => { d.selectedChatId = 'parent'; d.rightPanel = null; });
      setDraft('parent', { text: 'Please fix this and keep the rest unchanged.', annotations: [] });
      await new Promise(resolve => setTimeout(resolve, 400));
      setState(d => { d.chats.parent.title = 'Chat selection and annotations'; d.transcript = { chatId:'parent', ready:true, messages: [
        {id:'preview-user',role:'user',status:'complete',createdAt:Date.now()-120000,deviceId:'remote',parts:[{kind:'text',id:'u',text:'Make chat selection, keyboard copy, and annotations work properly.'}]},
        {id:'preview-answer',role:'assistant',status:'complete',createdAt:Date.now()-60000,deviceId:'remote',parts:[{kind:'text',id:'a',text:'## Chat interactions\n\nSelect any passage in the conversation. The selection remains stable while new output streams in.\n\n### Keyboard copy\n\nCmd+C copies selected text directly. Inputs and code editors keep their own copy behavior.\n\n### Annotate a passage\n\nHighlight the text you want to discuss. The annotation popover appears above your selection, and your note is added to the top of the composer.'}]}
      ],contextUsage:null,notice:null}; });
    })()`);
    await page.waitFor("!!document.querySelector('[data-entry=preview-answer] .md p')");
    await select('[data-entry=preview-answer] .md .md-block:last-child p');
    await page.screenshot(`${shots}/selection-toolbar.png`);
    await page.click('.t-annotate-trigger');
    await page.waitFor("document.activeElement === document.querySelector('.t-annotation-popover textarea')");
    await page.type('Keep this stable when the next response streams in.');
    const above = await page.eval(`(() => {
      const selected = document.querySelector('[data-entry=preview-answer] .md .md-block:last-child p').getBoundingClientRect();
      const popup = document.querySelector('.t-annotation-popover').getBoundingClientRect();
      return popup.bottom < selected.top;
    })()`);
    assert.equal(above, true, 'annotation input stays above the highlighted passage');
    await page.screenshot(`${shots}/annotation-popover.png`);
    await page.click('.t-annotation-add');
    await page.waitFor("document.querySelectorAll('.cmp-annotation').length === 1");
    await page.screenshot(`${shots}/annotation-in-composer.png`);
    console.log(await page.eval("({font:getComputedStyle(document.body).fontFamily, background:getComputedStyle(document.body).backgroundColor})"));
  }
  console.log("PASS native keyboard copy, input copy, stable selection, anchored annotation popover, composer context and draft persistence");
} finally {
  await page?.close();
  await server.close();
}
