// Run against the Vite dev server: ZUSE_WEB_TEST_URL=http://127.0.0.1:5173 node e2e/phone-widget.mjs
import { chromium } from "playwright-core";
import { mkdir } from "node:fs/promises";
import { resolve } from "node:path";
const origin = process.env.ZUSE_WEB_TEST_URL ?? "http://127.0.0.1:5173";
const output = resolve(process.env.ZUSE_WEB_TEST_OUTPUT ?? "../../.context/phone-widget");
await mkdir(output, { recursive: true });
const browser = await chromium.launch({ executablePath: process.env.ZUSE_CHROME ?? "/usr/bin/google-chrome", headless: true, args: ["--no-sandbox"] });
try {
  const page = await browser.newPage({ viewport: { width: 780, height: 420 }, deviceScaleFactor: 2 });
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.route(`${origin}/phone-widget-fixture`, route => route.fulfill({ contentType: "text/html", body: '<html data-theme="dark"><body style="background:var(--bg)"><div id="root"></div><script type="module" src="/e2e/fixtures/phone-widget.tsx"></script></body></html>' }));
  await page.goto(`${origin}/phone-widget-fixture`);
  await page.getByRole("region", { name: "Release 2.4" }).waitFor();
  const link = page.getByRole("link", { name: "Open all" });
  if (await link.getAttribute("href") !== "https://example.com/pulls") throw new Error("The button lost its link");
  if (await page.getByRole("link", { name: "Ask about it" }).count()) throw new Error("A button for the chat must not leave it");
  if (await page.getByRole("meter", { name: "Tests" }).getAttribute("aria-valuetext") !== "184 of 200") throw new Error("The gauge does not say its value");
  for (const theme of ["dark", "light"]) {
    await page.evaluate(theme => { document.documentElement.dataset.theme = theme; }, theme);
    await page.screenshot({ path: resolve(output, `web-${theme}.png`) });
  }
  if (errors.length) throw new Error(errors.join("\n"));
  console.log("PASS: widget cards show their items, links and both themes.");
} finally { await browser.close(); }
