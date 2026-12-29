// Goes back to an earlier message in the browser, over a stand-in computer: the question, the draft, and Undo.
// Run: node e2e/rewind.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/rewind", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
const q = JSON.stringify;
const has = text => `document.body.innerText.includes(${q(text)})`;
const button = label => `[...document.querySelectorAll('button')].filter(b => b.offsetParent).find(b => b.textContent.trim() === ${q(label)})`;
const press = async label => { await page.waitFor(`(() => { const b = ${button(label)}; return !!b && !b.disabled; })()`); await page.eval(`${button(label)}.click()`); };
const pencils = `[...document.querySelectorAll('.t-entry[data-role=user] [aria-label="Edit from here"]')]`;
const asked = method => page.eval(`computer.asked.filter(call => call.method === ${q(method)}).map(call => call.params)`);
const draft = () => page.eval(`document.querySelector('.cmp-input').value`);
const files = () => page.eval(`[...document.querySelectorAll('.cmp-root [title*="cart-notes"], .cmp-root [aria-label*="cart-notes"]')].length`);
const ready = `document.querySelectorAll('.cmp-thumb[data-state=ready][title="cart-notes.md"]').length === 1`;
const gone = text => page.waitFor(`!${has(text)}`);
const shot = async name => { await new Promise(done => setTimeout(done, 350)); await page.screenshot(`${out}/${name}.png`); };
const MESSAGE = "Change the order, and follow cart-notes.md for the rounding.";
const changed = { stopsWork: true, files: { state: "changed", count: 8, files: [["cart/total.ts", 14, 9], ["cart/total.test.ts", 32, 0], ["cart/round.ts", 11, 0], ["emails/receipt.tsx", 6, 4], ["emails/receipt.test.tsx", 18, 2], ["checkout/summary.tsx", 3, 3], ["checkout/summary.test.tsx", 9, 0], ["docs/pricing.md", 0, 12]].map(([path, additions, deletions]) => ({ path, additions, deletions })) } };

try {
  const url = `http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/rewind.html`;
  page = await openBrowser(url, { width: 1280, height: 860 });
  const open = async () => { await page.waitFor(`${pencils}.length === 2`, 15000); };
  await open();
  const theme = name => page.eval(`document.documentElement.dataset.theme = ${q(name)}`);
  // The footer shows on hover; a picture has no pointer.
  await page.eval(`document.head.insertAdjacentHTML('beforeend', '<style>.t-entry[data-role=user] .t-meta { opacity: 1 !important; }</style>')`);
  await shot("messages");

  await page.eval(`answer({ slow: true })`);
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(`!!document.querySelector('.t-meta-btn[data-busy]')`);
  assert.equal(await page.eval(`${pencils}.length`), 0, "one at a time");
  await shot("looking");
  await page.eval(`answer({ slow: false })`);
  await gone("I also changed the receipt email");
  await page.waitFor(has("Went back 1 message"));
  assert.equal(await draft(), MESSAGE);
  await page.waitFor(ready);
  assert.deepEqual((await asked("RewindChat")).map(({ messageId, restoreFiles, targetDeviceId }) => ({ messageId, restoreFiles, targetDeviceId })), [{ messageId: "m3", restoreFiles: false, targetDeviceId: "mac" }]);
  await shot("went-back");
  console.log("ok  with nothing to decide the message is the draft again");

  await press("Undo");
  await page.waitFor(has("I also changed the receipt email"));
  await gone("Went back 1 message");
  assert.equal(await draft(), "");
  assert.equal(await files(), 0);
  console.log("ok  Undo returns the chat and empties the box");

  await open();
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(ready);
  await page.eval(`${pencils}[0].click()`);
  await page.waitFor(`document.querySelector('.cmp-input').value.startsWith('The cart total is wrong')`);
  assert.ok((await draft()).endsWith(MESSAGE));
  await press("Undo");
  await page.waitFor(`document.querySelector('.cmp-input').value === ""`);
  assert.equal(await files(), 0);
  console.log("ok  one Undo after going back twice takes both messages out of the box");

  await open();
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(ready);
  const notes = change => page.eval(`import("/src/features/composer/drafts.ts").then(drafts => { ${change} })`);
  await notes(`drafts.addDraftAnnotation("chat1", { quote: "shipping", note: "Why?" })`);
  await press("Undo");
  await gone("Went back 1 message");
  assert.equal(await notes(`return drafts.draftFor("chat1").annotations.length`), 1, "a note added since stays");
  await notes(`drafts.clearDraft("chat1"); for (const file of drafts.attachmentsFor("chat1")) drafts.removeAttachment("chat1", file.id)`);
  console.log("ok  Undo keeps a note added since");

  await open();
  await page.eval(`answer({ preview: ${q(changed)} })`);
  await page.eval(`${pencils}[0].click()`);
  await page.waitFor(has("8 files changed since then"));
  await page.waitFor(has("The agent is still working."));
  await page.waitFor(`document.querySelectorAll('.t-rewind-files li').length === 8`);
  const before = (await asked("RewindChat")).length;
  assert.equal(await page.eval(`${pencils}.length`), 2, "nothing changes unasked");
  await shot("files-changed");
  await theme("dark");
  await shot("files-changed-dark");
  await press("Cancel");
  await gone("8 files changed since then");
  assert.equal((await asked("RewindChat")).length, before);
  await page.eval(`${pencils}[0].click()`);
  await press("Put files back");
  await page.waitFor(has("Files were put back too"));
  const last = (await asked("RewindChat")).at(-1);
  assert.deepEqual([last.messageId, last.restoreFiles], ["m1", true]);
  await page.waitFor(`document.querySelector('.cmp-input').value.startsWith('The cart total is wrong')`);
  await shot("went-back-to-the-start-dark");
  await theme("light");
  console.log("ok  changed files are asked about, and Cancel changes nothing");

  await page.eval(`(() => { const box = document.querySelector('.cmp-input'); box.value = 'Mine now'; box.dispatchEvent(new InputEvent('input', { bubbles: true })); })()`);
  await press("Undo");
  await page.waitFor(has("I also changed the receipt email"));
  assert.equal(await draft(), "Mine now");
  console.log("ok  Undo leaves a message that was changed");

  await open();
  await page.eval(`answer({ preview: { stopsWork: false, files: { state: "unavailable", reason: "notAWorktree" } } })`);
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(has("only in a worktree"));
  await shot("files-stay");
  await press("Go back");
  await page.waitFor(has("Went back 1 message"));
  assert.equal(await draft(), `${MESSAGE}\n\nMine now`);
  await page.eval(`say("Use [API_KEY](zuse-secret:/data/pasted-keys/${"0123456789abcdef".repeat(2)}) for the shop.")`);
  await gone("Went back 1 message");
  console.log("ok  what was being written stays below, and Undo ends with the next message");

  await page.waitFor(`${pencils}.length === 2`);
  await page.eval(`${pencils}[1].click()`);
  await press("Go back");
  await page.waitFor(has("Went back 1 message"));
  assert.ok((await draft()).startsWith("Use [API_KEY] for the shop."));
  assert.equal(await page.eval(`document.querySelector('[aria-label="Pasted keys"]')?.children.length`), 1);
  console.log("ok  a key in the message is a key again");

  await page.call("Page.reload", { ignoreCache: true });
  await open();
  await page.eval(`answer({ fail: "The agent did not stop in time. Try again." })`);
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(has("The agent did not stop in time"));
  await page.waitFor(has("I also changed the receipt email"));
  await shot("failed");
  await page.eval(`answer({ fail: null, lostFiles: true })`);
  await page.eval(`${pencils}[1].click()`);
  await page.waitFor(has("Went back 1 message"));
  await page.waitFor(`document.querySelector('.cmp-root').innerHTML.includes("This file could not be returned")`);
  await shot("file-lost");
  await page.eval(`change({ archived: true })`);
  await page.waitFor(`${pencils}.length === 0`);
  console.log("ok  a refusal and a lost file say so, and an archived chat doesn't offer it");
} catch (error) {
  await page?.screenshot(`${out}/broken.png`).catch(() => {});
  console.error(page?.errors.slice(-3).join("\n"));
  throw error;
} finally {
  await page?.close?.();
  await server.close();
}
