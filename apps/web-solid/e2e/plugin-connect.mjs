// Run against the Vite dev server: ZUSE_WEB_TEST_URL=http://127.0.0.1:5173 node e2e/plugin-connect.mjs
import { chromium } from "playwright-core";
import { mkdir } from "node:fs/promises";
import { resolve } from "node:path";
const origin = process.env.ZUSE_WEB_TEST_URL ?? "http://127.0.0.1:5173";
const output = resolve(process.env.ZUSE_WEB_TEST_OUTPUT ?? "../../.context/agent-mcp");
await mkdir(output, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.ZUSE_CHROME ?? "/usr/bin/google-chrome", headless: true, args: ["--no-sandbox"] });
try {
  const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.route(`${origin}/plugin-connect-fixture`, route => route.fulfill({ contentType: "text/html", body: '<html data-theme="dark"><div id="root"></div><script type="module" src="/e2e/fixtures/plugin-connect.tsx"></script></html>' }));
  await page.goto(`${origin}/plugin-connect-fixture`);
  await page.getByRole("button", { name: "Connect", exact: true }).waitFor();
  await page.getByText("Reports", { exact: true }).waitFor();
  for (const theme of ["dark", "light"]) {
    await page.evaluate(theme => { document.documentElement.dataset.theme = theme; }, theme);
    await page.screenshot({ path: resolve(output, `connect-${theme}.png`) });
  }
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  const key = page.getByLabel(/API key|Bearer token|Token/i).first();
  await key.waitFor();
  if (await key.getAttribute("type") !== "password") throw new Error("Credential input must conceal its value");
  await key.fill("fixture-key-that-must-stay-in-the-form");
  await page.evaluate(async () => { const fixture = await import("/e2e/fixtures/plugin-connect.tsx"); fixture.showSecondCard(); });
  await page.getByText("Another integration card arrived while you were entering a key.", { exact: true }).waitFor();
  if (await page.locator(".t-connect-card button").isEnabled()) throw new Error("A second card can discard an open setup form");
  if (await key.inputValue() !== "fixture-key-that-must-stay-in-the-form") throw new Error("A new card cleared the active credential form");
  await page.screenshot({ path: resolve(output, "credential-form.png") });
  if (errors.length) throw new Error(errors.join("\n"));
  console.log("PASS: generated connection card renders both themes; Connect opens the secure credential form.");
} finally { await browser.close(); }
