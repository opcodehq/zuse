// Drive the compiled client using one Chromium context per fixture account.
import { readFile, writeFile, mkdir } from "node:fs/promises";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";

const state = fileURLToPath(new URL("../../../.context/live-test-1208/", import.meta.url));
const require = createRequire(path.join(state, "playwright", "package.json"));
const { chromium } = require("playwright-core");
const clients = JSON.parse(await readFile(process.env.TEAM_LIVE_CLIENTS ?? path.join(state, "clients.json"), "utf8"));
const script = process.argv[2] ? JSON.parse(await readFile(process.argv[2], "utf8")) : [];
const shotDirectory = path.join(state, "shots");
await mkdir(shotDirectory, { recursive: true });
const browser = await chromium.launch({
    executablePath: process.env.CHROME_BIN ?? "/usr/bin/google-chrome",
    headless: process.env.TEAM_LIVE_HEADED !== "1",
    args: ["--no-sandbox", "--disable-dev-shm-usage", "--disable-background-networking", "--enable-unsafe-webgpu", "--use-angle=swiftshader"],
});
const evidence = {};
const pages = {};
const pause = (milliseconds) => new Promise(resolve => setTimeout(resolve, milliseconds));

async function click(page, locator) {
    const bounds = await locator.boundingBox({ timeout: 5000 });
    if (!bounds) throw new Error("Element did not render");
    await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
    await pause(120);
    await page.mouse.down();
    await pause(100);
    await page.mouse.up();
}

async function localOnly(route) {
    const url = new URL(route.request().url());
    if (url.hostname === "127.0.0.1") await route.continue();
    else await route.abort();
}

try {
    for (const [person, target] of Object.entries(clients)) {
        const context = await browser.newContext({ viewport: { width: 1420, height: 910 },
            colorScheme: "dark" });
        await context.route("**/*", localOnly);
        const page = await context.newPage();
        const errors = [];
        page.on("pageerror", error => errors.push(error.message));
        page.on("console", message => {
            if (message.type() === "error" || /panic/i.test(message.text())) {
                const origin = message.location()?.url ?? "";
                if (origin.startsWith("http://127.0.0.1") || /panic/i.test(message.text())) {
                    errors.push(message.text());
                }
            }
        });
        const origin = new URL(target.origin);
        if (origin.hostname !== "127.0.0.1") throw new Error("Browser origin must use loopback");
        await page.goto(`${origin.origin}/#token=${encodeURIComponent(target.browserToken)}`);
        await page.waitForFunction(() => !window.location.hash);
        evidence[person] = { errors, steps: [] };
        pages[person] = page;
    }
    await pause(1500);

    for (const step of script) {
        const page = pages[step.person];
        if (!page) throw new Error(`Unknown account ${step.person}`);
        const row = { ...step };
        try {
            if (step.clickText) await click(page, page.getByText(step.clickText, { exact: true }).first());
            if (step.clickRole) {
                const [role, name] = step.clickRole;
                await click(page, page.getByRole(role, { name, exact: true }).first());
            }
            if (step.clickPoint) {
                await page.mouse.move(...step.clickPoint);
                await pause(120);
                await page.mouse.down();
                await pause(100);
                await page.mouse.up();
            }
            if (step.press) await page.keyboard.press(step.press);
            if (step.type) await page.keyboard.insertText(step.type);
            if (step.colorScheme) await page.emulateMedia({ colorScheme: step.colorScheme });
            await pause(step.wait ?? 400);
            if (step.expectText) await page.getByText(step.expectText, { exact: true }).first().waitFor({ timeout: 5000 });
            if (step.shot) await page.screenshot({ path: path.join(shotDirectory, path.basename(step.shot)) });
            row.passed = true;
        } catch (error) {
            row.passed = false;
            row.error = error.message;
        }
        evidence[step.person].steps.push(row);
    }

    for (const [person, page] of Object.entries(pages)) {
        evidence[person].text = await page.locator("body").innerText();
        await page.screenshot({ path: path.join(shotDirectory, `${process.env.TEAM_LIVE_SHOT_PREFIX ?? ""}${person}-browser.png`) });
    }
} finally {
    await writeFile(process.env.TEAM_LIVE_BROWSER_LOG ?? path.join(state, "browser.json"), JSON.stringify(evidence, null, 2));
    await browser.close();
}
