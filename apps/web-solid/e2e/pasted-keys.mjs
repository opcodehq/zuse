// Keys pasted into the web composer, over stand-in replies: what the box shows, stores and sends.
// Needs the key detector: bun run build:wasm. Run: node e2e/pasted-keys.mjs   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const out = process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/pasted-keys", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
// Made up, and cut in two so that nothing takes them for leaked keys.
const ANTHROPIC = ["sk-ant-", "api03-MadeUpValue0123456789abcdefghijk"].join("");
const NPM = ["npm_", "MadeUpValue0123456789abcdefghijklmnop"].join("");
let page;
const box = "document.querySelector('.cmp-input')";
const text = () => page.eval(`${box}.value`);
const chips = () => page.eval("[...document.querySelectorAll('.cmp-secret .cmp-truncate')].map(chip => chip.textContent)");
const sent = async method => (await page.eval(`keys.sent(${JSON.stringify(method)})`)).at(-1);
const paste = value => page.eval(`(${box}.focus(), keys.paste(${JSON.stringify(value)}))`);
const until = expression => page.waitFor(expression);
const says = value => until(`document.body.innerText.includes(${JSON.stringify(value)})`);
const shot = async name => { await new Promise(resolve => setTimeout(resolve, 250)); await page.screenshot(`${out}/${name}.png`); };
const press = label => page.eval(`[...document.querySelectorAll('.cmp-secret-action')].find(b => b.textContent === ${JSON.stringify(label)} || b.ariaLabel === ${JSON.stringify(label)}).click()`);
const enter = () => page.eval(`(${box}.focus(), ${box}.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })), true)`);
const everywhere = () => page.eval("JSON.stringify([{ ...localStorage }, { ...sessionStorage }, document.documentElement.outerHTML, document.querySelector('.cmp-input')?.value])");
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/fixtures/pasted-keys.html`, { width: 1280, height: 860 });
  await until("!!window.keys && keys.detector() !== 'loading'");
  assert.equal(await page.eval("keys.detector()"), "ready");
  await page.eval("keys.theme('dark')");
  await until(box);

  assert.equal(await paste("only words, and OPENAI_API_KEY without a value"), false);
  assert.equal(await paste(`Check the last deploys with ANTHROPIC_API_KEY=${ANTHROPIC} and publish with ${NPM} after that`), true);
  await until("document.querySelectorAll('.cmp-secret').length === 2");
  assert.equal(await text(), "Check the last deploys with [ANTHROPIC_API_KEY] and publish with [NPM_TOKEN] after that");
  assert.deepEqual(await chips(), ["ANTHROPIC_API_KEY", "NPM_TOKEN"]);
  await shot("pasted-keys-dark");
  await new Promise(resolve => setTimeout(resolve, 400)); // Drafts are stored after a short pause.
  assert.ok((await everywhere()).includes("[NPM_TOKEN]"));
  for (const value of [ANTHROPIC, NPM]) assert.ok(!(await everywhere()).includes(value));
  console.log("ok  each key becomes a chip and its value is in neither the page nor its storage");

  const removeLast = async () => {
    await page.eval(`(e => e.setSelectionRange(e.value.lastIndexOf(']') + 1, e.value.lastIndexOf(']') + 1))(${box})`);
    await page.key("Backspace", "Backspace", 8);
  };
  await removeLast();
  await until("document.querySelectorAll('.cmp-secret').length === 1");
  await page.eval("document.execCommand('undo')");
  await until("document.querySelectorAll('.cmp-secret').length === 2");
  await removeLast();
  await until("document.querySelectorAll('.cmp-secret').length === 1");
  assert.equal(await text(), "Check the last deploys with [ANTHROPIC_API_KEY] and publish with  after that");
  console.log("ok  a chip goes and comes back whole");

  await press("Paste as text");
  await until("!document.querySelector('.cmp-secret')");
  assert.ok((await text()).includes(`ANTHROPIC_API_KEY=${ANTHROPIC} and`));
  await page.eval(`${box}.dispatchEvent(new KeyboardEvent('keydown', { key: 'V', code: 'KeyV', ctrlKey: true, shiftKey: true, bubbles: true }))`);
  assert.equal(await paste(ANTHROPIC), false);
  console.log("ok  Paste as text and the plain paste shortcut keep a key as text");

  await page.eval(`(${box}.focus(), ${box}.select(), document.execCommand('delete'))`);
  await page.eval("keys.capable(false)");
  await paste(`Sign in with ${ANTHROPIC}`);
  await until("document.querySelector('.cmp-secret')");
  assert.equal(await text(), "Sign in with [ANTHROPIC_API_KEY]");
  await enter();
  await says("Update Zuse on the computer that runs this chat");
  assert.equal(await sent("StorePastedKey"), undefined);
  assert.equal((await page.eval("keys.sent('QueueCommand')")).length, 0);
  await shot("pasted-keys-older-computer-dark");
  await page.eval("(keys.capable(true), keys.storageError('The key couldn\\'t be stored on the computer that runs the chat.'))");
  await enter();
  await says("The key couldn't be stored on the computer that runs the chat.");
  assert.ok((await text()).includes("[ANTHROPIC_API_KEY"));
  await page.eval("keys.storageError(null)");
  console.log("ok  a key that can't be stored is not sent, and the draft stays");

  await page.eval("keys.theme('light')");
  await shot("pasted-keys-light");
  await enter();
  await until("document.querySelector('.md a[data-key]')");
  const { value, targetDeviceId } = await sent("StorePastedKey");
  assert.deepEqual([value, targetDeviceId], [ANTHROPIC, "studio"]);
  const { prompt } = (await sent("QueueCommand")).command.request;
  assert.equal(prompt, `Sign in with [ANTHROPIC_API_KEY](zuse-secret:/home/dev%20%28work%29/.zuse/pasted-keys/${"1".padStart(32, "0")})`);
  assert.ok(!(await everywhere()).includes(ANTHROPIC));
  assert.equal(await text(), "");
  await shot("pasted-keys-sent-light");
  await page.eval("keys.theme('dark')");
  await shot("pasted-keys-sent-dark");
  console.log("ok  the computer that runs the chat gets the value and the message only its file");

  await paste("```\nexport ANTHROPIC_API_KEY=" + ANTHROPIC + "\nnpm run deploy\n```");
  await until("document.querySelector('.cmp-secret')");
  await enter();
  await until("[...document.querySelectorAll('.t-root pre')].some(code => code.textContent.includes('ANTHROPIC_API_KEY') && !code.textContent.includes('zuse-secret'))");
  console.log("ok  a key in a code block shows as its name");

  const outside = "[DEPLOY_KEY](zuse-secret:/home/dev/.ssh/id_ed25519)";
  await page.eval(`(${box}.focus(), document.execCommand('insertText', false, ${JSON.stringify(`Use ${outside}`)}))`);
  await enter();
  await until(`[...document.querySelectorAll('.t-root .md')].some(message => message.textContent.includes(${JSON.stringify(outside)}))`);
  console.log("ok  a link to any other file shows its whole path");

  await paste(ANTHROPIC);
  await until("document.querySelector('.cmp-secret')");
  await new Promise(resolve => setTimeout(resolve, 400));
  await page.call("Page.reload");
  await until("!!window.keys && keys.detector() === 'ready' && !!document.querySelector('.cmp-secret[data-state=gone]')");
  await enter();
  await says("is no longer in memory. Paste it again or remove its chip.");
  await shot("pasted-keys-reloaded");
  console.log("ok  a reload forgets the value and says so");
} catch (error) {
  await page?.screenshot(`${out}/failure.png`).catch(() => {});
  throw error;
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
