// Photographs what a person on the $1 week sees in Settings, over the stand-in controller.
// Run: node e2e/capture-trial.mjs [dark|light]   (ZUSE_PREVIEW_OUT sets the folder)
import { createServer } from "vite";
import { mkdirSync } from "node:fs";
import { openBrowser } from "./harness.mjs";

const root = new URL("..", import.meta.url).pathname;
const theme = process.argv[2] === "light" ? "light" : "dark";
const out = `${process.env.ZUSE_PREVIEW_OUT ?? new URL("../../../artifacts/web-trial", import.meta.url).pathname}/${theme}`;
mkdirSync(out, { recursive: true });
const server = await createServer({ root, configFile: `${root}/vite.config.ts`, logLevel: "error", server: { host: "127.0.0.1", port: 0, hmr: false, watch: null } });
await server.listen();
let page;
// Runs in the page: the plan of someone who paid $1 a minute ago, or has used the week's minutes.
const serve = (used) => {
  const DAY = 86_400_000, now = Date.now();
  const plan = { planId: "cloud-trial", planName: "Cloud trial", priceMicros: 1_000_000, trial: true, trialEndsAt: now + 7 * DAY, renewsAt: now + 7 * DAY, includedMachineMinutes: 480, usedMachineMinutes: used, remainingMachineMinutes: 480 - used, extraMachineMinutes: 0, extraChargeMicros: 0, overageCapMicros: 0, payAsYouGo: false, usageHold: used >= 480, holdReason: used >= 480 ? "trial-allowance-used" : null, defaultMachineRate: 4, maxVcpus: 8, maxMemoryMib: 32768 };
  const summary = { currency: "usd", status: "active", periodStart: now, periodEnd: now + 7 * DAY, basePriceMicros: 0, includedProviderCostMicros: 1_000_000, providerCostMicros: 0, storageCostMicros: 0, includedUsedMicros: 0, includedRemainingMicros: 1_000_000, overageProviderCostMicros: 0, overageChargeMicros: 0, overageCapMicros: 0, markupBasisPoints: 0, currentInvoiceEstimateMicros: 0, usageProvisional: false, plan };
  hosted.account({ signedIn: true, org: "org_acme", subscribed: true, github: true, role: "owner", projects: ["acme/storefront"], agents: ["claude"], workspaces: [{ id: "org_acme", name: "Acme", role: "owner" }], extra: { CloudBillingSummary: summary } });
};
try {
  page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/hosted.html`, { width: 1280, height: 900 });
  await page.waitFor("!!window.hosted", 60000);
  await page.eval(`document.documentElement.dataset.theme = '${theme}'`);
  for (const [name, used] of [["just-paid", 0], ["minutes-used", 480]]) {
    await page.eval(`(${serve})(${used})`);
    await page.waitFor("!document.querySelector('.ob') && !!document.querySelector('.app')");
    await page.eval("hosted.route({ kind: 'settings', section: 'billing' })");
    await new Promise(r => setTimeout(r, 2500));
    await page.screenshot(`${out}/${name}.png`);
    console.log(name, (await page.eval("document.body.innerText")).slice(0, 900).replace(/\n+/g, " | "));
  }
} finally { await page?.close?.(); await server.close(); }
process.exit(0);
