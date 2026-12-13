// Composer end to end against a disposable engine and a scripted agent (e2e/composer-fixture.mjs).
// The engine gets a temporary HOME and a PATH without user tool directories, so no real agent can run.
// Usage: node e2e/composer.mjs   (ZUSE_SHOTS=/dir saves screenshots, ZUSE_ASSETS reuses a build)
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, truncateSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { buildApp, openBrowser, startEngine } from "./harness.mjs";
import { agentPath, writeComposerAgent } from "./composer-fixture.mjs";

const shots = process.env.ZUSE_SHOTS;
const scratch = mkdtempSync(join(tmpdir(), "zuse-cmp-"));
const project = join(scratch, "demo");
mkdirSync(join(project, "src"), { recursive: true });
writeFileSync(join(project, "src/main.rs"), "fn main() {}\n");
writeFileSync(join(project, "README.md"), "# demo\n");
const gitEnv = { ...process.env, GIT_AUTHOR_NAME: "Fixture", GIT_AUTHOR_EMAIL: "fixture@example.invalid", GIT_COMMITTER_NAME: "Fixture", GIT_COMMITTER_EMAIL: "fixture@example.invalid" };
execFileSync("git", ["init", "-q", "-b", "main"], { cwd: project });
execFileSync("git", ["add", "."], { cwd: project });
execFileSync("git", ["commit", "-qm", "init"], { cwd: project, env: gitEnv });
const image = join(scratch, "shot.png");
const pdf = join(scratch, "LK-300使用说明.pdf");
// A real two-page PDF, including byte offsets, so the preview must render it.
const objects = [
  "<< /Type /Catalog /Pages 2 0 R >>",
  "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>",
  "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << >> /Contents 4 0 R >>",
  "<< /Length 0 >>\nstream\n\nendstream",
  "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] /Resources << >> /Contents 4 0 R >>",
];
let pdfText = "%PDF-1.4\n";
const offsets = [0];
for (const [index, object] of objects.entries()) {
  offsets.push(Buffer.byteLength(pdfText));
  pdfText += `${index + 1} 0 obj\n${object}\nendobj\n`;
}
const xref = Buffer.byteLength(pdfText);
pdfText += `xref\n0 6\n0000000000 65535 f \n${offsets.slice(1).map(offset => `${String(offset).padStart(10, "0")} 00000 n \n`).join("")}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n${xref}\n%%EOF\n`;
writeFileSync(pdf, pdfText);
writeFileSync(image, Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64"));
const big = join(scratch, "big.png");
const document = join(scratch, "picked.txt");
writeFileSync(document, "Selected from the attachment picker.\n");
const html = join(scratch, "page.html");
writeFileSync(html, "<script>window.__attachmentExecuted = true</script>");
const markdown = join(scratch, "preview.md");
writeFileSync(markdown, '# Preview heading\n\n**Bold**\n\n<script>window.__attachmentExecuted = true</script>\n\n![remote](https://example.invalid/track.png)\n\n[unsafe](javascript:alert(1))');
const audio = join(scratch, "sound.wav");
const wav = Buffer.alloc(44 + 8000);
wav.write('RIFF', 0); wav.writeUInt32LE(wav.length - 8, 4); wav.write('WAVEfmt ', 8);
wav.writeUInt32LE(16, 16); wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22);
wav.writeUInt32LE(8000, 24); wav.writeUInt32LE(8000, 28); wav.writeUInt16LE(1, 32); wav.writeUInt16LE(8, 34);
wav.write('data', 36); wav.writeUInt32LE(8000, 40); wav.fill(128, 44);
writeFileSync(audio, wav);
writeFileSync(big, "");
truncateSync(big, 33 * 1024 * 1024);
mkdirSync(join(scratch, "home"));
process.env.ZUSE_WORKTREES_DIR = join(scratch, "worktrees");
process.env.PATH = "/usr/local/bin:/usr/bin:/bin";

const assets = process.env.ZUSE_ASSETS ?? buildApp();
const engine = await startEngine({ assets, env: { HOME: join(scratch, "home") } });
// Match the browser's workspace binding when issuing fixture RPCs directly.
const rawRpc = engine.rpc.bind(engine);
const engineInfo = await rawRpc("EngineInfo");
const profileBinding = engineInfo.capabilities?.find(value => value.startsWith("workspace-runtime-binding:"))?.slice("workspace-runtime-binding:".length);
engine.rpc = (method, params = {}) => rawRpc(method, profileBinding ? { ...params, _zuseProfile: profileBinding } : params);
writeComposerAgent(agentPath(engine.root));
const page = await openBrowser(engine.url, { width: 1280, height: 820 });
// Lets the test drop the engine socket and hold reconnects off, and keeps sign-in pages from opening.
await page.call("Page.addScriptToEvaluateOnNewDocument", {
  source: `(() => { const Real = window.WebSocket; window.__sockets = []; window.__blockWS = false; window.WebSocket = class extends Real { constructor(url, p) { super(window.__blockWS ? "ws://127.0.0.1:9/blocked" : url, p); window.__sockets.push(this); } }; window.__dropWS = () => { window.__blockWS = true; window.__sockets.forEach((s) => s.close()); }; window.open = (url) => { (window.__opened ??= []).push(url); return null; }; })();`,
});

// The stubs only reach documents loaded after they are registered.
await page.call("Page.reload", { ignoreCache: true });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = JSON.stringify;
const E = (expression) => page.eval(expression);
const step = async (name, fn) => {
  process.stdout.write(`- ${name} … `);
  try { await fn(); } catch (error) {
    await shot("failure");
    console.error(await E(`document.querySelector('[role=dialog]')?.textContent ?? 'No open dialog'`));
    throw error;
  }
  console.log("ok");
};
const shot = async (name) => shots && (await page.screenshot(join(shots, `composer-${name}.png`)));
const expect = (value, what) => {
  if (!value) throw new Error(what);
};
const input = `document.querySelector(".cmp-input")`;
const value = () => E(`${input}.value`);
const focusInput = () => E(`(() => { ${input}.focus(); return true })()`);
const clearInput = async () => {
  await E(`(() => { const t = ${input}; t.focus(); t.select(); return true })()`);
  await page.key("Backspace", "Backspace", 8);
};
const pills = () => E(`[...document.querySelectorAll(".cmp-pill")].map((e) => e.innerText.split("\\n").join(" | "))`);
const pick = async (selector, text) => {
  await page.waitFor(`[...document.querySelectorAll(${q(selector)})].some((e) => e.innerText.includes(${q(text)}))`);
  await E(`(() => { document.querySelectorAll("[data-cmp-test]").forEach((e) => e.removeAttribute("data-cmp-test")); const e = [...document.querySelectorAll(${q(selector)})].find((e) => e.innerText.includes(${q(text)})); if (!e) throw new Error("missing " + ${q(text)}); e.setAttribute("data-cmp-test", ""); return true })()`);
  await page.press("[data-cmp-test]");
};
const enter = (modifiers = 0) => page.key("Enter", "Enter", 13, modifiers);
const chatId = () => E(`window.__zuse.view.selectedChatId`);
const status = (id) => `window.__zuse.state.sessions[${q(id)}]?.status`;
const setFiles = async (files) => {
  const doc = await page.call("DOM.getDocument", {});
  const node = await page.call("DOM.querySelector", { nodeId: doc.result.root.nodeId, selector: ".cmp-root input[type=file]" });
  await page.call("DOM.setFileInputFiles", { nodeId: node.result.nodeId, files });
};

const verifyAttachmentDownloads = async () => {
    await E(`(() => {
      window.__attachmentDownloads = [];
      window.__anchorClick = HTMLAnchorElement.prototype.click;
      HTMLAnchorElement.prototype.click = function() {
        const name = this.download;
        void fetch(this.href).then(async response => {
          const blob = await response.blob();
          const bytes = new Uint8Array(await blob.arrayBuffer());
          window.__attachmentDownloads.push({ name, mime: blob.type, data: btoa(String.fromCharCode(...bytes)) });
        });
      };
      return true;
    })()`);
    try {
      for (const file of [pdf, image, document, html]) {
        const name = file.split('/').pop();
        await page.press(`.t-attachments button[aria-label="Download ${name}"]`);
        await page.waitFor(`window.__attachmentDownloads.some(item => item.name === ${q(name)})`);
        const result = await E(`window.__attachmentDownloads.find(item => item.name === ${q(name)})`);
        expect(result.mime === 'application/octet-stream', `${name} downloads with inert MIME`);
        expect(result.data === readFileSync(file).toString('base64'), `${name} download retains original bytes`);
      }
      expect(!await E(`window.__attachmentExecuted`), 'HTML attachment did not execute');
    } finally {
      await E(`HTMLAnchorElement.prototype.click = window.__anchorClick; true`);
    }
};

try {
  await page.waitFor(`typeof window.__dropWS === "function" && window.__zuse?.state.connection.kind === "connected" && window.__zuse.state.workspaceSynced`);
  const deviceId = await E(`window.__zuse.state.localDeviceId`);

  await step("onboarding offers a project or a project-less start", async () => {
    await page.waitFor(`document.querySelector(".cmp-onboarding-title")?.textContent === "Add a project to get started"`);
    await shot("onboarding");
    await page.press(".cmp-onboarding .cmp-link");
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build today?" && document.activeElement === ${input}`);
  });

  await step("uploaded PDF opens in the composer", async () => {
    await setFiles([pdf]);
    await page.waitFor(`document.querySelector('.cmp-thumb[data-state=ready]') !== null`);
    await page.press('button[aria-label="Open LK-300使用说明.pdf"]');
    await page.waitFor(`!!document.querySelector('.attachment-pdf canvas[aria-label="PDF page 1 of 2"]')`);
    await E(`(() => { const area = document.querySelector('.attachment-pdf .ws-pdf-page'); area.scrollTop = area.scrollHeight; return true; })()`);
    await page.waitFor(`!!document.querySelector('.attachment-pdf canvas[aria-label="PDF page 2 of 2"]')`);
    expect(await E(`document.querySelector('.attachment-pdf .ws-pdf-page').scrollTop > 0`), 'scrolling reveals the second PDF page');
    await pick('[role=dialog] button', 'Close');
    await page.press('button[aria-label="Remove LK-300使用说明.pdf"]');
  });

  await step("staged attachments use equal cards and middle-truncated filenames without downloads", async () => {
    const long = join(scratch, 'Feature-Check-资源与解压说明-2026-12-11-with-a-long-filename.txt');
    writeFileSync(long, 'Long filename');
    await setFiles([pdf, image, document, html, long]);
    await page.waitFor(`document.querySelectorAll('.cmp-thumb[data-state=ready]').length === 5`);
    for (const width of [1280, 390]) {
      await page.call('Emulation.setDeviceMetricsOverride', { width, height: 820, deviceScaleFactor: 1, mobile: false });
      await page.waitFor(`[...document.querySelectorAll('.cmp-filename')].some(e => e.textContent.includes('…') && !e.textContent.endsWith('.txt') && e.title.endsWith('long-filename.txt'))`);
      expect(await E(`[...document.querySelectorAll('.cmp-filename')].every(e => parseFloat(getComputedStyle(e).fontSize) === 12)`), 'filenames use the smaller font');
      expect(await E(`[...document.querySelectorAll('.attachment-meta')].some(e => e.textContent.endsWith(' · TXT'))`), 'extension appears beside the file size');
      expect(await E(`[...document.querySelectorAll('.cmp-thumb')].every(e => e.offsetWidth === 192 && e.offsetHeight >= ${width === 390 ? 50 : 64})`), 'images and files use the responsive card dimensions');
      expect(await E(`document.querySelectorAll('.cmp-attachments [aria-label^="Download "]').length === 0`), 'staged attachments have no download controls');
      expect(await E(`[...document.querySelectorAll('.cmp-thumb-remove')].every(e => getComputedStyle(e).opacity === '1')`), 'remove buttons are always visible');
      await shot(`attachment-cards-${width}`);
    }
    await E(`document.querySelectorAll('.cmp-thumb-remove').forEach(button => button.click()); true`);
    await page.waitFor(`document.querySelectorAll('.cmp-thumb').length === 0 && !document.querySelector('[role=dialog]')`);
    await page.call('Emulation.setDeviceMetricsOverride', { width: 1280, height: 820, deviceScaleFactor: 1, mobile: false });
    await page.waitFor(`window.innerWidth === 1280`);
  });

  await step("text and Markdown previews remain inert", async () => {
    for (const file of [document, html, markdown]) {
      const name = file.split('/').pop();
      await setFiles([file]);
      await page.waitFor(`document.querySelector('.cmp-thumb[data-state=ready]') !== null`);
      await page.press(`button[aria-label="Open ${name}"]`);
      if (file === markdown) {
        await page.waitFor(`document.querySelector('.attachment-markdown h1')?.textContent === 'Preview heading'`);
        expect(await E(`document.querySelectorAll('.attachment-markdown script, .attachment-markdown img, .attachment-markdown [href^="javascript:"]').length === 0`), 'Markdown blocks active content and remote images');
      } else {
        await page.waitFor(`document.querySelector('.attachment-text, .attachment-preview .code-body code')?.textContent === ${q(readFileSync(file, 'utf8'))}`);
      }
      expect(!await E(`window.__attachmentExecuted`), 'preview did not execute HTML');
      await pick('[role=dialog] button', 'Close');
      await page.press(`button[aria-label="Remove ${name}"]`);
    }
  });

  await step("audio and video previews load with native playback controls", async () => {
    const video = join(scratch, 'clip.webm');
    const encoded = await E(`new Promise(resolve => {
      const canvas = document.createElement('canvas'); canvas.width = 32; canvas.height = 32;
      const stream = canvas.captureStream(10);
      const recorder = new MediaRecorder(stream, { mimeType: 'video/webm' });
      const chunks = [];
      recorder.ondataavailable = event => chunks.push(event.data);
      recorder.onstop = async () => {
        const bytes = new Uint8Array(await new Blob(chunks).arrayBuffer());
        stream.getTracks().forEach(track => track.stop());
        resolve(btoa(String.fromCharCode(...bytes)));
      };
      recorder.start();
      const timer = setInterval(() => { canvas.getContext('2d').fillRect(0, 0, 32, 32); }, 50);
      setTimeout(() => { clearInterval(timer); recorder.stop(); }, 400);
    })`);
    writeFileSync(video, Buffer.from(encoded, 'base64'));
    for (const [file, tag] of [[audio, 'audio'], [video, 'video']]) {
      const name = file.split('/').pop();
      await setFiles([file]);
      await page.waitFor(`document.querySelector('.cmp-thumb[data-state=ready]') !== null`);
      await page.press(`button[aria-label="Open ${name}"]`);
      await page.waitFor(`document.querySelector('.attachment-preview ${tag}')?.readyState >= 1`);
      expect(await E(`document.querySelector('.attachment-preview ${tag}').controls && !document.querySelector('.attachment-preview ${tag}').autoplay`), `${tag} uses native controls without autoplay`);
      await pick('[role=dialog] button', 'Close');
      expect(await E(`document.querySelector('.attachment-preview ${tag}') === null`), `${tag} player is removed on close`);
      await page.press(`button[aria-label="Remove ${name}"]`);
    }
  });

  await step("project chip searches and picks by keyboard", async () => {
    await engine.rpc("Mutate", { op: "createSpace", spaceId: "cmp-space", deviceId, path: project, name: "demo", gitDetected: true });
    await page.waitFor(`Object.keys(window.__zuse.state.spaces).length === 1`);
    await page.press(`button[aria-label="Project"]`);
    await page.waitFor(`document.activeElement?.placeholder === "Search projects…"`);
    await page.type("dem");
    await enter();
    await page.waitFor(`document.querySelector(".cmp-heading")?.textContent === "What should we build in demo?" && document.activeElement === ${input}`);
  });

  await step("access, plan and model choices shape the new chat", async () => {
    await page.press(`[aria-label^="Permission mode"]`);
    await pick("[role=menuitemradio]", "Full access");
    await page.waitFor(`document.querySelector('[aria-label^="Permission mode"]').innerText.includes("Full access")`);
    await page.press(`[aria-label="Add to message"]`);
    await pick("[role^=menuitem]", "Plan mode");
    await page.waitFor(`!!document.querySelector('[aria-label="Exit plan mode"]')`);
    await focusInput();
    await page.key("p", "KeyP", 80, 1);
    await page.waitFor(`document.activeElement?.getAttribute("aria-label") === "Search models"`);
    await page.type("sonnet");
    await page.waitFor(`document.querySelector(".cmp-model-row[data-active=true]")?.innerText.startsWith("Sonnet")`, 20000).catch(async (error) => {
      console.log(await E(`JSON.stringify({ picker: document.querySelector(".cmp-models")?.innerText, active: document.activeElement?.outerHTML.slice(0, 120), value: document.activeElement?.value })`));
      throw error;
    });
    await enter();
    await page.waitFor(`document.querySelector(".cmp-model")?.innerText.startsWith("Sonnet") && document.activeElement === ${input}`);
    await shot("landing");
    await page.type("hello project");
    await enter();
    await page.waitFor(`!!window.__zuse.view.selectedChatId`);
    const id = await chatId();
    await page.waitFor(`window.__zuse.state.chats[${q(id)}]?.config?.model === "claude-sonnet-5"`);
    const config = await E(`JSON.stringify(window.__zuse.state.chats[${q(id)}].config)`);
    expect(config.includes(`"sandbox":"danger-full-access"`) && config.includes(`"plan":true`), `config ${config}`);
  });

  await step("the reply streams in and the context ring reads it", async () => {
    await page.waitFor(`window.__zuse.state.transcript?.messages.some((m) => m.role === "assistant" && m.parts.some((p) => p.text === "Fixture reply."))`, 20000);
    await page.waitFor(`document.querySelector(".cmp-ring")?.getAttribute("aria-label") === "Context: 40K / 200K, 20% used"`);
    await page.press(".cmp-ring");
    await page.waitFor(`document.querySelector(".cmp-usage-card")?.innerText.includes("Available")`);
    await page.key("Escape", "Escape", 27);
  });

  await step("@ mentions search the project and send as file links", async () => {
    await focusInput();
    await page.type("check @mai");
    await page.waitFor(`[...document.querySelectorAll(".cmp-popup [role=option]")].some((e) => e.innerText.includes("main.rs"))`);
    await enter();
    expect((await value()) === "check @src/main.rs ", "mention inserted");
    await enter();
    await page.waitFor(`window.__zuse.state.transcript.messages.some((m) => m.role === "user" && m.parts.some((p) => p.text?.includes("(zuse-file:src/main.rs)")))`);
  });

  await step("/ lists agent commands and Zuse commands; /model opens the picker", async () => {
    await page.waitFor(`${status(await chatId())} !== "working"`, 20000);
    await focusInput();
    await page.type("/");
    await page.waitFor(`[...document.querySelectorAll(".cmp-popup [role=option]")].some((e) => e.innerText.startsWith("/review"))`, 20000);
    await shot("slash");
    await page.type("mod");
    await enter();
    await page.waitFor(`!!document.querySelector(".cmp-models")`);
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`!document.querySelector(".cmp-models") && document.activeElement === ${input}`);
  });

  await step("a live run queues, reorders, edits, removes and stops", async () => {
    const id = await chatId();
    await clearInput();
    await page.type("please go slowly");
    await enter();
    await page.waitFor(`${status(id)} === "working"`);
    await page.waitFor(`document.querySelector(".cmp-stop")?.disabled === false`);
    for (const text of ["alpha", "bravo", "charlie"]) {
      await page.type(text);
      expect((await E(`document.querySelector(".cmp-send")?.getAttribute("aria-label")`)) === "Queue message", "queue label");
      await enter();
      await sleep(300);
    }
    await page.waitFor(`window.__zuse.state.queue[${q(id)}]?.length === 3`);
    await E(`document.querySelector(".cmp-queue-handle").focus()`);
    await page.key("ArrowDown", "ArrowDown", 40, 1);
    await page.waitFor(`window.__zuse.state.queue[${q(id)}][1]?.text === "alpha" && document.activeElement?.closest(".cmp-queue-row")?.innerText.startsWith("alpha")`);
    await E(`[...document.querySelectorAll(".cmp-queue-row")].find((r) => r.innerText.includes("charlie")).querySelector('[aria-label="Remove"]').click()`);
    await page.waitFor(`window.__zuse.state.queue[${q(id)}].length === 2`);
    await E(`[...document.querySelectorAll(".cmp-queue-row")].find((r) => r.innerText.includes("bravo")).querySelector('[aria-label="Edit"]').click()`);
    await page.waitFor(`${input}.value === "bravo" && document.activeElement === ${input} && !!document.querySelector(".cmp-queue-row[data-editing=true]")`);
    await shot("queue-editing");
    await page.type(" edited");
    await enter();
    await page.waitFor(`window.__zuse.state.queue[${q(id)}]?.[0]?.text === "bravo edited" && ${input}.value === ""`);
    await page.key("Escape", "Escape", 27);
    await sleep(100);
    await page.key("Escape", "Escape", 27);
    await page.waitFor(`${status(id)} !== "working"`, 20000);
    // A stopped run holds the queue; the row's primary action delivers it and the rest follow.
    await page.waitFor(`window.__zuse.state.queue[${q(id)}]?.length === 2`);
    await page.press(`.cmp-queue-row [data-primary="true"]`);
    await page.waitFor(`!window.__zuse.state.queue[${q(id)}]?.length`, 30000);
  });

  await step("the next run gets a working Stop key", async () => {
    const id = await chatId();
    await page.waitFor(`${status(id)} !== "working" && !window.__zuse.state.queue[${q(id)}]?.length`, 30000);
    await page.type("please go slowly");
    await enter();
    await page.waitFor(`${status(id)} === "working"`);
    await page.waitFor(`document.querySelector(".cmp-stop")?.disabled === false`);
    await page.press(".cmp-stop");
    await page.waitFor(`${status(id)} !== "working"`, 20000);
  });

  await step("provider errors show a specific row with Retry and Dismiss", async () => {
    await focusInput();
    await page.type("hit the usagelimit");
    await enter();
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Usage limit reached"))`, 20000);
    await shot("usage-error");
    const before = await E(`window.__zuse.state.transcript.messages.length`);
    await E(`[...document.querySelectorAll(".cmp-pill button")].find((b) => b.innerText === "Retry").click()`);
    await page.waitFor(`window.__zuse.state.transcript.messages.length > ${before} && window.__zuse.state.transcript.messages.filter((m) => m.role === "user").at(-1).parts[0].text === "hit the usagelimit"`, 20000);
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Usage limit reached"))`, 20000);
    await E(`document.querySelector('.cmp-pill [aria-label="Dismiss"]').click()`);
    await page.waitFor(`!document.querySelector(".cmp-pill")`);
  });

  await step("a sign-in error offers the agent's sign-in and can be cancelled", async () => {
    await page.type("now authfail");
    await enter();
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Signed out of Claude Code"))`, 20000);
    await E(`[...document.querySelectorAll(".cmp-pill button")].find((b) => b.innerText === "Sign in").click()`);
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill button")].some((b) => b.innerText.includes("Open browser again"))`, 20000);
    expect((await E(`window.__opened?.length`)) >= 1, "sign-in page opened");
    await E(`[...document.querySelectorAll(".cmp-pill button")].find((b) => b.innerText === "Cancel").click()`);
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill button")].some((b) => b.innerText === "Sign in")`);
  });

  await step("attachments upload from the picker, paste and drop; oversize files are refused", async () => {
    expect(await E(`!document.querySelector('.cmp-root input[type=file]').accept`), "picker accepts all file types");
    await setFiles([image, document, pdf, html]);
    await E(`(() => { const dt = new DataTransfer(); dt.items.add(new File(["notes"], "notes.txt", { type: "text/plain" })); ${input}.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true })); return true })()`);
    await E(`(() => { const dt = new DataTransfer(); dt.items.add(new File(["x"], "drop.txt", { type: "text/plain" })); document.querySelector(".cmp-column").dispatchEvent(new DragEvent("drop", { dataTransfer: dt, bubbles: true, cancelable: true })); return true })()`);
    await page.waitFor(`document.querySelectorAll(".cmp-thumb[data-state=ready]").length === 6`);
    await setFiles([big]);
    await page.waitFor(`!!document.querySelector(".cmp-thumb[data-state=error]")`);
    await shot("attachments");
    await focusInput();
    await page.type("look at these");
    await enter();
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Couldn't send"))`);
    await E(`document.querySelector(".cmp-thumb[data-state=error] .cmp-thumb-remove").click()`);
    await enter();
    await page.waitFor(`window.__zuse.state.transcript.messages.some((m) => m.role === "user" && m.parts.some((p) => p.text?.includes("Attached images (local files") && p.text.includes("notes.txt") && p.text.includes("shot.png") && p.text.includes("picked.txt") && p.text.includes("LK-300使用说明.pdf")))`);
    await page.waitFor(`document.querySelectorAll('.t-attachments .t-attachment-card').length >= 6`);
    expect(await E(`[...document.querySelectorAll('.t-attachment-card')].every(e => e.offsetWidth === 192 && e.offsetHeight >= 64)`), 'sent attachments have matching card sizes');
    expect(await E(`[...document.querySelectorAll('.t-attachment-card .attachment-name')].every(e => !e.textContent.endsWith('.pdf') && !e.textContent.endsWith('.png'))`), 'sent filename labels omit extensions');
    await shot('sent-attachment-cards');
    await verifyAttachmentDownloads();
    await page.press('.t-attachments button[aria-label="Open LK-300使用说明.pdf"]');
    await page.waitFor(`!!document.querySelector('.attachment-pdf canvas[aria-label="PDF page 1 of 2"]')`);
    await pick('[role=dialog] button', 'Close');
  });

  await step("Ctrl+S stashes a draft and the stash restores it; Alt+R searches sent messages", async () => {
    await page.waitFor(`${status(await chatId())} !== "working"`, 20000);
    await clearInput();
    await page.type("an idea for later");
    await page.key("s", "KeyS", 83, 2);
    await page.waitFor(`${input}.value === "" && document.querySelector(".cmp-stash")?.innerText.trim() === "1"`);
    await page.key("s", "KeyS", 83, 2);
    await page.waitFor(`document.querySelectorAll(".cmp-list-row").length === 1`);
    await enter();
    await page.waitFor(`${input}.value === "an idea for later" && !document.querySelector(".cmp-stash")`);
    await clearInput();
    await page.key("r", "KeyR", 82, 1);
    await page.type("project");
    await page.waitFor(`[...document.querySelectorAll(".cmp-list-row")].some((e) => e.innerText.startsWith("hello project"))`);
    await shot("history");
    await enter();
    await page.waitFor(`${input}.value === "hello project"`);
  });

  await step(":shortcodes complete to emoji", async () => {
    await clearInput();
    await page.type("nice :thu");
    await page.waitFor(`document.querySelector(".cmp-emoji [role=option]")?.innerText.includes(":thumbsup:")`);
    await enter();
    expect((await value()) === "nice 👍", "emoji accepted");
  });

  await step("losing the engine keeps the draft and says so; reconnecting clears it", async () => {
    await clearInput();
    await E(`window.__dropWS()`);
    await page.waitFor(`window.__zuse.state.connection.kind === "reconnecting"`);
    // The window's connection strip says it once; the composer does not repeat it.
    await page.waitFor(`document.querySelector(".cx-banner")?.innerText.includes("Reconnecting")`);
    expect(!(await E(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Reconnecting"))`)), "one reconnecting indicator");
    await focusInput();
    await page.type("while offline");
    await enter();
    await page.waitFor(`[...document.querySelectorAll(".cmp-pill")].some((e) => e.innerText.startsWith("Engine not connected"))`);
    expect((await value()) === "while offline", "draft kept");
    await shot("offline");
    await E(`window.__blockWS = false`);
    await page.waitFor(`window.__zuse.state.connection.kind === "connected"`, 30000);
    await page.waitFor(`!document.querySelector(".cmp-pill")`);
    await focusInput();
    await enter();
    await page.waitFor(`window.__zuse.state.transcript?.messages.some((m) => m.role === "user" && m.parts.some((p) => p.text === "while offline"))`);
  });

  await step("an archived chat shows the archive footer and unarchives", async () => {
    const id = await chatId();
    await engine.rpc("Mutate", { op: "setChatArchived", chatId: id, archived: true });
    await page.waitFor(`document.querySelector(".cmp-archived")?.innerText.includes("This chat is archived.")`);
    await page.press(`[aria-label="Unarchive thread"]`);
    await page.waitFor(`!document.querySelector(".cmp-archived") && window.__zuse.state.chats[${q(id)}].archived === false`);
  });

  await step("drafts are stored per chat", async () => {
    await page.waitFor(`${status(await chatId())} !== "working"`, 20000);
    await clearInput();
    await page.type("keep me");
    await sleep(400);
    expect((await E(`localStorage.getItem("zuse.web.composer.drafts.v1")`)).includes("keep me"), "draft stored");
  });

  if (page.errors.length) throw new Error(`page errors:\n${page.errors.join("\n")}`);
  console.log("composer ok");
} finally {
  await page.close();
  await engine.close();
  if (!process.env.ZUSE_ASSETS) rmSync(assets, { recursive: true, force: true });
  rmSync(scratch, { recursive: true, force: true });
}
