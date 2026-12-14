import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

const script = readFileSync(
	new URL("./mcp-sign-in.js", import.meta.url),
	"utf8",
);
for (const outcome of ["success", "rejected", "disconnected"]) {
	test(`owner sign-in clears the fragment before exchange: ${outcome}`, async () => {
		const events = [];
		const status = { textContent: "" };
		const location = {
			hash: "#token=private-owner-token",
			pathname: "/mcp/connect",
			search: "",
			reload: () => events.push("reload"),
		};
		runInNewContext(script, {
			location,
			history: {
				replaceState: (_state, _title, url) => {
					assert.equal(url, "/mcp/connect");
					location.hash = "";
					events.push("clear");
				},
			},
			document: { getElementById: () => status },
			fetch: async (url, options) => {
				assert.equal(location.hash, "");
				assert.equal(url, "/api/session");
				assert.equal(options.method, "POST");
				assert.equal(JSON.parse(options.body).token, "private-owner-token");
				events.push("exchange");
				if (outcome === "disconnected") throw new Error("offline");
				return { ok: outcome === "success" };
			},
		});
		await new Promise((resolve) => setTimeout(resolve, 0));
		assert.deepEqual(
			events,
			outcome === "success"
				? ["clear", "exchange", "reload"]
				: ["clear", "exchange"],
		);
		assert.equal(status.textContent.includes("private-owner-token"), false);
		if (outcome !== "success")
			assert.ok(status.textContent.includes("Manage connections"));
	});
}
test("opening management without an owner fragment does not attempt sign-in", () => {
	runInNewContext(script, { location: { hash: "" } });
});
