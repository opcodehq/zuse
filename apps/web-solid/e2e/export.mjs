// Exporting a chat from the sidebar menu: each format downloads, and the zip bundles the attachments its
// documents link to. Runs against a disposable engine and the fixture agent; nothing leaves the machine.
// Usage: node e2e/export.mjs   (ZUSE_ASSETS reuses a build)
import { agentPath, writeComposerAgent } from "./composer-fixture.mjs";
import { buildApp, openBrowser, repo, startEngine } from "./harness.mjs";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { strFromU8, unzipSync } from "fflate";

const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==", "base64");
mkdirSync(join(repo, "tmp"), { recursive: true });
const scratch = mkdtempSync(join(repo, "tmp", "export-e2e-"));
const picture = join(scratch, "picture.png");
writeFileSync(picture, PNG);

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const home = join(scratch, "home");
mkdirSync(home);
let engine;
let page;
const q = JSON.stringify;
const E = (expression) => page.eval(expression);

/** The row menu's entry with this label, driven with real pointer events. */
async function menu(chatId, ...path) {
  await E(`document.querySelector('.sb-row[data-chat-id="${chatId}"]').dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 200, clientY: 200 })); true`);
  for (const label of path) {
    const find = `[...document.querySelectorAll(".menu-item")].find((e) => e.textContent.trim().startsWith(${q(label)}))`;
    await page.waitFor(`!!(${find})`);
    await E(`(${find}).setAttribute("data-e2e", "menu-target"); true`);
    await page.press(`[data-e2e="menu-target"]`);
    await E(`document.querySelectorAll("[data-e2e]").forEach((e) => e.removeAttribute("data-e2e")); true`);
  }
}

/** Downloads the page starts, with their bytes. A click on a download link is caught before the browser acts on it. */
async function download(run) {
  const before = await E(`window.__downloads.length`);
  await run();
  await page.waitFor(`window.__downloads.length === ${before + 1}`, 60000);
  const { name, base64 } = await E(`window.__downloads[${before}]`);
  return { name, bytes: new Uint8Array(Buffer.from(base64, "base64")) };
}

try {
  engine = await startEngine({ assets, env: { HOME: home } });
  // This agent streams text the way the engine reads it, which the default fixture agent does not.
  writeComposerAgent(agentPath(engine.root));
  page = await openBrowser(engine.url, { width: 1280, height: 820 });
  await page.waitFor(`window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced && window.__zuse.state.localDeviceId`);
  // Start a project-less chat from the composer, with a picture, answered by the fixture agent.
  await page.waitFor(`document.querySelector(".cmp-onboarding-title")?.textContent === "Add a project to get started"`);
  await page.press(".cmp-onboarding .cmp-link");
  await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build today?" && document.activeElement === document.querySelector(".cmp-input")`);

  await E(`(() => {
    window.__downloads = [];
    const click = HTMLAnchorElement.prototype.click;
    HTMLAnchorElement.prototype.click = function () {
      if (!this.download) return click.call(this);
      const name = this.download;
      void fetch(this.href).then(async (response) => {
        const bytes = new Uint8Array(await response.arrayBuffer());
        let binary = "";
        for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
        window.__downloads.push({ name, base64: btoa(binary) });
      });
    };
    return true;
  })()`);

  const doc = await page.call("DOM.getDocument", {});
  const input = await page.call("DOM.querySelector", { nodeId: doc.result.root.nodeId, selector: ".cmp-root input[type=file]" });
  await page.call("DOM.setFileInputFiles", { nodeId: input.result.nodeId, files: [picture] });
  await page.waitFor(`document.querySelector('.cmp-thumb[data-state=ready]') !== null`);
  await page.type("What is in the picture &copy; &amp; 说明书\n\n```ts\nlet answer = 42;\n```");
  await page.key("Enter", "Enter", 13);
  await page.waitFor(`window.__zuse.view.selectedChatId && window.__zuse.state.transcript?.messages.some((m) => m.role === "assistant" && m.status === "complete")`, 30000);
  const chatId = await E(`window.__zuse.view.selectedChatId`);
  await page.waitFor(`document.querySelector('.sb-row[data-chat-id="${chatId}"]')`);

  const markdown = await download(() => menu(chatId, "Export", "Markdown"));
  assert.match(markdown.name, /^.+-\d{4}-\d\d-\d\d\.md$/);
  const md = Buffer.from(markdown.bytes).toString("utf8");
  assert.match(md, /^# \S/);
  assert.match(md, /What is in the picture &copy; &amp; 说明书/, "Markdown keeps the text as typed");
  assert.ok(md.includes("```ts\nlet answer = 42;\n```"), "a code block stays a code block");
  assert.match(md, /Fixture reply\./);
  assert.match(md, /^- picture\.png$/m, "a lone markdown file names the attachment");
  assert.ok(!md.includes(scratch) && !md.includes(engine.root), "no device path leaks into the export");

  const json = await download(() => menu(chatId, "Export", "JSON"));
  const parsed = JSON.parse(Buffer.from(json.bytes).toString("utf8"));
  assert.equal(parsed.format, "zuse-chat-export");
  assert.deepEqual(parsed.messages[0].blocks.filter((b) => b.kind === "attachment").map(({ name, mime }) => ({ name, mime })), [{ name: "picture.png", mime: "image/png" }]);

  const html = await download(() => menu(chatId, "Export", "HTML"));
  const page1 = Buffer.from(html.bytes).toString("utf8");
  assert.match(page1, /<img src="data:image\/png;base64,/, "the picture is embedded");
  assert.ok(!page1.includes("<a href="), "a lone page does not link to files it does not have");
  assert.match(page1, /<pre><code><span style="color:var\(--shiki-token-keyword\);">let<\/span>/, "code is coloured");
  assert.ok(page1.includes("--shiki-token-keyword:#7924b2") && page1.includes("--shiki-token-keyword:#c084fc"), "the page defines the colours it uses");

  const pdf = await download(() => menu(chatId, "Export", "PDF (brief)"));
  assert.equal(Buffer.from(pdf.bytes.subarray(0, 5)).toString(), "%PDF-");
  assert.match(pdf.name, /^[^/]+-\d{4}-\d\d-\d\d\.pdf$/);
  // Chinese text needs the Noto font loaded in the browser and embedded in the file.
  assert.ok(Buffer.from(pdf.bytes).includes("NotoSansSC"), "the brief PDF embeds the Chinese font");
  assert.ok(Buffer.from(pdf.bytes).includes("Courier"), "the brief PDF sets code in Courier");

  const detailed = await download(() => menu(chatId, "Export", "PDF (detailed)"));
  assert.equal(Buffer.from(detailed.bytes.subarray(0, 5)).toString(), "%PDF-");
  assert.match(detailed.name, /-detailed\.pdf$/);
  assert.ok(Buffer.from(detailed.bytes).includes("NotoSansSC"), "the detailed PDF embeds the Chinese font");

  const zip = await download(() => menu(chatId, "Export", "Zip with attachments"));
  assert.match(zip.name, /\.zip$/);
  // ZUSE_EXPORT_DIR keeps the downloads, to look at them.
  if (process.env.ZUSE_EXPORT_DIR) for (const file of [markdown, json, html, pdf, detailed, zip]) writeFileSync(join(process.env.ZUSE_EXPORT_DIR, file.name), file.bytes);
  const files = unzipSync(zip.bytes);
  const stem = zip.name.replace(/\.zip$/, "");
  assert.deepEqual(
    Object.keys(files).sort(),
    [`${stem}/attachments/picture.png`, `${stem}/${stem}-detailed.pdf`, `${stem}/${stem}.html`, `${stem}/${stem}.json`, `${stem}/${stem}.md`, `${stem}/${stem}.pdf`].sort(),
  );
  assert.deepEqual(Buffer.from(files[`${stem}/attachments/picture.png`]), PNG, "the attachment arrives unchanged");
  assert.match(strFromU8(files[`${stem}/${stem}.md`]), /\[picture\.png\]\(attachments\/picture\.png\)/);
  assert.equal(JSON.parse(strFromU8(files[`${stem}/${stem}.json`])).messages[0].blocks.find((b) => b.kind === "attachment").file, "attachments/picture.png");
  assert.match(strFromU8(files[`${stem}/${stem}.html`]), /<a href="attachments\/picture\.png"><img src="data:image\/png/);
  for (const name of [`${stem}.pdf`, `${stem}-detailed.pdf`]) assert.equal(Buffer.from(files[`${stem}/${name}`].subarray(0, 5)).toString(), "%PDF-");

  assert.deepEqual(page.errors.filter((e) => !/favicon/i.test(e)), [], "the page logs no errors");
  console.log("export: ok");
} finally {
  await page?.close().catch(() => {});
  await engine?.close();
  rmSync(scratch, { recursive: true, force: true });
}
