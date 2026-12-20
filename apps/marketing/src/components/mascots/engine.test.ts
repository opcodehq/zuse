import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";

// The landing page's mascots are a copy of the web client's engine; this fails
// when the app's has moved on. Fix with `node scripts/sync-mascots.mjs`.
test("the mascot engine matches the web client's", () => {
	const script = fileURLToPath(new URL("../../../scripts/sync-mascots.mjs", import.meta.url));
	expect(() => execFileSync("node", [script, "--check"], { stdio: "pipe" })).not.toThrow();
});
