// Drive the compiled GPUI canvas against the real per-person engines.
import { readFile, writeFile, mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { browser, sleep } from "../harness.mjs";

const state = fileURLToPath(new URL("../../../.context/live-test-1208/", import.meta.url));
const clients = JSON.parse(await readFile(process.env.TEAM_LIVE_CLIENTS ?? path.join(state, "clients.json"), "utf8"));
const steps = process.argv[2] ? JSON.parse(await readFile(process.argv[2], "utf8")) : [];
const people = process.argv.slice(3);
const evidence = {};

process.env.AGENT_BROWSER_EXECUTABLE_PATH ??= process.env.CHROME_BIN ?? "/usr/bin/google-chrome";
process.env.AGENT_BROWSER_ALLOWED_DOMAINS = "127.0.0.1";
process.env.AGENT_BROWSER_PROXY = "http://127.0.0.1:1";
process.env.AGENT_BROWSER_PROXY_BYPASS = "127.0.0.1";
await mkdir(path.join(state, "shots"), { recursive: true });

async function click(page, coordinates) {
    page.run(["mouse", "move", ...coordinates.map(String)]);
    await sleep(120);
    page.run(["mouse", "down"]);
    await sleep(100);
    page.run(["mouse", "up"]);
}

function shot(page, filename) {
    page.screenshot(path.join("live-test-1208", "shots", path.basename(filename)));
}

for (const [person, target] of Object.entries(clients)) {
    if (people.length && !people.includes(person)) continue;
    const origin = new URL(target.origin);
    if (origin.protocol !== "http:" || origin.hostname !== "127.0.0.1") {
        throw new Error("Expected a loopback canvas origin");
    }
    origin.hash = "token=" + encodeURIComponent(target.browserToken);
    const page = browser(`${process.env.TEAM_LIVE_BROWSER_SESSION ?? "team-live-canvas"}-${person}`);
    const entry = evidence[person] = { steps: [] };
    try {
        page.open(origin.href);
        page.wait("Boolean(window.wasmBindings)");
        await sleep(1500);
        for (const step of steps.filter(step => step.person === person)) {
            if (step.viewport) page.run(["set", "viewport", ...step.viewport.map(String)]);
            if (step.click) await click(page, step.click);
            if (step.press) page.run(["press", step.press]);
            if (step.type) page.run(["keyboard", "inserttext", step.type]);
            if (step.scroll) {
                const [x, y, delta] = step.scroll.map(String);
                page.run(["mouse", "move", x, y]);
                page.run(["mouse", "wheel", delta, "0"]);
            }
            await sleep(step.wait ?? 400);
            if (step.shot) shot(page, step.shot);
            entry.steps.push(step);
        }
        entry.ready = true;
        entry.errors = page.run(["errors"]).errors;
        shot(page, `${process.env.TEAM_LIVE_SHOT_PREFIX ?? "canvas-"}${person}-browser.png`);
    } catch (error) {
        entry.error = error.message;
        process.exitCode = 1;
    } finally {
        if (process.env.TEAM_LIVE_KEEP_BROWSER !== "1") page.close();
        await writeFile(process.env.TEAM_LIVE_BROWSER_LOG ?? path.join(state, "canvas-browser.json"),
            JSON.stringify(evidence, null, 2));
    }
}
