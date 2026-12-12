import assert from "node:assert/strict";
import { test } from "node:test";
import { Effect } from "effect";
import { FetchHttpClient, HttpClient } from "effect/unstable/http";
import { bearerScopes } from "../packages/sdk/src/implementation/oauth-challenge.ts";
import { discoveredScopes } from "../packages/sdk/src/implementation/oauth-scopes.ts";
import { makeOAuthProtocol } from "../packages/sdk/src/implementation/oauth-protocol.ts";

test("scope precedence preserves explicit and challenge permissions", () => {
	assert.deepEqual(
		discoveredScopes(["custom:write"], "query:read", ["other:read"], []),
		["custom:write"],
	);
	assert.deepEqual(
		discoveredScopes(
			[],
			"query:read custom:write query:read",
			["other:read"],
			[],
		),
		["query:read", "custom:write"],
	);
	assert.deepEqual(
		discoveredScopes([], undefined, ["query:read"], ["other:read"]),
		["query:read"],
	);
	assert.deepEqual(
		discoveredScopes(undefined, undefined, undefined, ["query:read"]),
		["query:read"],
	);
	assert.deepEqual(discoveredScopes([], undefined, [], ["query:read"]), [
		"query:read",
	]);
	assert.deepEqual(discoveredScopes([], undefined, undefined, undefined), []);
	assert.equal(
		bearerScopes(
			'Basic scope="wrong", Bearer resource_metadata="https://mcp.example.test/meta", scope="query:read dashboard:read"',
		),
		"query:read dashboard:read",
	);
	assert.equal(
		bearerScopes('Basic scope="wrong", Bearer realm="tools"'),
		undefined,
	);
	assert.equal(
		bearerScopes('Bearer scope="query:read", scope="other:read"'),
		undefined,
	);
});

test("large metadata catalogs select read and identity scopes, while explicit lists remain intact", () => {
	const supported = [
		"openid",
		"profile",
		"email",
		"introspection",
		...Array.from({ length: 40 }, (_, i) => `product${i}:write`),
		"query:read",
		"dashboard:read",
	];
	assert.deepEqual(discoveredScopes([], undefined, supported, []), [
		"openid",
		"profile",
		"email",
		"introspection",
		"query:read",
		"dashboard:read",
	]);
	assert.deepEqual(discoveredScopes(supported, undefined, [], []), supported);
	assert.deepEqual(
		discoveredScopes([], supported.join(" "), [], []),
		supported,
	);
});

test("empty OAuth definition scopes reach the authorize URL through MCP metadata and challenge fallback", async () => {
	const original = globalThis.fetch;
	let challenged: string | undefined;
	let resourceScopes: string[] | undefined = ["query:read", "dashboard:read"];
	globalThis.fetch = async (input, init) => {
		const url = new URL(input instanceof Request ? input.url : String(input));
		if (url.pathname === "/mcp")
			return new Response(null, {
				status: 401,
				headers: {
					"www-authenticate": `Bearer resource_metadata="https://mcp.example.test/resource"${challenged === undefined ? "" : `, scope="${challenged}"`}`,
				},
			});
		if (url.pathname === "/resource")
			return Response.json({
				resource: "https://mcp.example.test/mcp",
				authorization_servers: ["https://auth.example.test"],
				...(resourceScopes === undefined
					? {}
					: { scopes_supported: resourceScopes }),
			});
		assert.equal(url.hostname, "auth.example.test");
		return Response.json({
			issuer: "https://auth.example.test",
			authorization_endpoint: "https://auth.example.test/authorize",
			token_endpoint: "https://auth.example.test/token",
			scopes_supported: ["server:read"],
			token_endpoint_auth_methods_supported: ["none"],
			code_challenge_methods_supported: ["S256"],
		});
	};
	const authorize = () =>
		Effect.runPromise(
			Effect.gen(function* () {
				const httpClient = yield* HttpClient.HttpClient;
				const protocol = makeOAuthProtocol({
					httpClient,
					clientName: "Zuse",
					urlPolicy: { allowLoopbackHttp: false, allowedHttpOrigins: [] },
				});
				const resolved = yield* protocol.discover({
					type: "oauth2",
					discover: "https://mcp.example.test/mcp",
					scopes: [],
					response: {},
				});
				assert.ok(resolved.server.authorization_endpoint);
				return yield* protocol.authorize({
					server: {
						...resolved.server,
						authorization_endpoint: resolved.server.authorization_endpoint!,
					},
					client: { client_id: "fixture", token_endpoint_auth_method: "none" },
					redirectUri: "https://app.example.test/callback",
					scopes: resolved.scopes,
				});
			}).pipe(Effect.provide(FetchHttpClient.layer)),
		);
	try {
		assert.equal(
			new URL((await authorize()).authorizationUrl).searchParams.get("scope"),
			"query:read dashboard:read",
		);
		challenged = "requested:write";
		assert.equal(
			new URL((await authorize()).authorizationUrl).searchParams.get("scope"),
			"requested:write",
		);
		challenged = undefined;
		resourceScopes = undefined;
		assert.equal(
			new URL((await authorize()).authorizationUrl).searchParams.get("scope"),
			"server:read",
		);
	} finally {
		globalThis.fetch = original;
	}
});
