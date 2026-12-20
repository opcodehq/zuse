// Copy the Intern mascot engine from the web client, so the landing page's
// mascots move exactly like the app's. `--check` fails when the copy is stale.
import { readFile, writeFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const at = (path) => fileURLToPath(new URL(path, import.meta.url));
const FROM = "../../web-solid/src/features/interns/";
const TO = "../src/components/mascots/engine/";
const FILES = ["mascot-clock.ts", "mascot-draw.ts", "mascot-motion.ts", "mascot-pose.ts", "mascot-shapes.ts", "mascots.ts"];
const HEADER = "// Copied from apps/web-solid/src/features/interns by scripts/sync-mascots.mjs. Do not edit.\n";

let stale = false;
for (const file of FILES) {
	const source = await readFile(at(FROM + file), "utf8");
	// The app's settings and transcript types, swapped for the local stand-ins.
	const text =
		HEADER +
		source
			.replace(`from "../settings/prefs"`, `from "./types"`)
			.replace(`from "../transcript/turn-activity"`, `from "./types"`);
	if (!process.argv.includes("--check")) await writeFile(at(TO + file), text);
	else if ((await readFile(at(TO + file), "utf8").catch(() => "")) !== text) {
		console.error(`Stale ${file}; run \`node scripts/sync-mascots.mjs\` in apps/marketing.`);
		stale = true;
	}
}
if (stale) process.exit(1);
