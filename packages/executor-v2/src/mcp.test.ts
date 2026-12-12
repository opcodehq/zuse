import assert from "node:assert/strict";
import { test } from "node:test";
import { Effect } from "effect";
import { mcpClientEffect } from "../packages/apps/src/implementation/mcp.ts";

test("live discovery keeps auth, query, Accept and empty capabilities; RPC errors retain safe details", async () => {
	const original = globalThis.fetch;
	const methods: string[] = [];
	let fixtureFailure: unknown;
	globalThis.fetch = async (url, init) => {
		try {
			const request = new Request(url, init);
			assert.equal(request.url, "https://mcp.example.test/mcp?mode=tools");
			assert.equal(
				request.headers.get("authorization"),
				"Bearer fixture-token",
			);
			if (request.method !== "POST") return new Response("", { status: 405 });
			assert.match(request.headers.get("accept") ?? "", /application\/json/);
			assert.match(request.headers.get("accept") ?? "", /text\/event-stream/);
			const body = await request.json();
			methods.push(body.method);
			// HTTP fetch exposes an empty stream for a 202 response. A
			// synthetic null body cannot be read by Effect's stream adapter.
			if (body.id === undefined) return new Response("", { status: 202 });
			if (body.method === "initialize") {
				assert.deepEqual(body.params.capabilities, {});
				return Response.json({
					jsonrpc: "2.0",
					id: body.id,
					result: {
						protocolVersion: "2025-06-18",
						capabilities: { tools: {} },
						serverInfo: { name: "fixture", version: "1" },
					},
				});
			}
			return Response.json({
				jsonrpc: "2.0",
				id: body.id,
				error: {
					code: -32603,
					message: "Internal error Bearer fixture-token https://secret.test",
				},
			});
		} catch (error) {
			fixtureFailure = error;
			throw error;
		}
	};
	try {
		const error = await Effect.runPromise(
			mcpClientEffect({
				url: "https://mcp.example.test/mcp?mode=tools",
				headers: { Authorization: "Bearer fixture-token" },
			}).pipe(
				Effect.flatMap((client) => client.list),
				Effect.flip,
			),
		);
		assert.ifError(fixtureFailure);
		assert.equal(error._tag, "McpError");
		if (error._tag !== "McpError") throw new Error("Expected MCP failure");
		assert.ok(methods.includes("initialize"));
		assert.ok(methods.includes("notifications/initialized"));
		assert.ok(methods.includes("tools/list"));
		assert.equal(error.phase, "discover");
		assert.equal(error.reason, "json_rpc");
		assert.equal(error.rpcCode, -32603);
		assert.equal(error.message, "Internal error");
		assert.ok(!JSON.stringify(error).includes("fixture-token"));
	} finally {
		globalThis.fetch = original;
	}
});
