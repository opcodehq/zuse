import { AdapterValidationError, validateAdapter } from "./adapter.ts";
/** Private process boundary. The public Rust API authenticates every caller. */

import { AsyncLocalStorage } from "node:async_hooks";
import {
	createCipheriv,
	createDecipheriv,
	createHash,
	randomBytes,
	timingSafeEqual,
} from "node:crypto";
import { createServer } from "node:http";
import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { WebStandardStreamableHTTPServerTransport } from "@modelcontextprotocol/sdk/server/webStandardStreamableHttp.js";
import {
	CallToolRequestSchema,
	ListToolsRequestSchema,
} from "@modelcontextprotocol/sdk/types.js";
import { createPluginEngine } from "../vendor/runtime.mjs";
import { operationErrorCode, pluginErrorDetails } from "./errors.ts";
import { PLUGIN_MCP_TOOLS as tools } from "./tools.ts";
import type {
	EngineConnection,
	EnginePlugin,
	PluginEngine,
	StateCodec,
} from "./types.ts";

process.on("uncaughtException", () => {
	console.error("executor_process_failed");
	process.exit(1);
});
process.on("unhandledRejection", () => {
	console.error("executor_process_failed");
	process.exit(1);
});
const databaseUrl = process.env.ZUSE_EXECUTOR_DATABASE_URL!;
const encryptionKey = process.env.ZUSE_EXECUTOR_ENCRYPTION_KEY!;
const token = process.env.ZUSE_EXECUTOR_TOKEN!;
const proxy = process.env.ZUSE_EXECUTOR_EGRESS!;
if (!databaseUrl || !encryptionKey || !token || !proxy)
	throw new Error("Executor configuration missing");
// Every SDK and state statement shares this many connections (default 1).
const rawMaxConnections = process.env.ZUSE_EXECUTOR_DB_MAX_CONNECTIONS ?? "1";
const maxConnections = Number(rawMaxConnections);
if (
	!/^[0-9]+$/.test(rawMaxConnections) ||
	maxConnections < 1 ||
	maxConnections > 16
)
	throw new Error("Invalid executor connection limit");
const key = Buffer.from(encryptionKey, "base64url");
const nativeFetch = globalThis.fetch;
type Budget = {
	bytes: number;
	requests: number;
	signal: AbortSignal;
	/** False once the request settled; its budget never pays for later work. */
	open: boolean;
	adapterAuth?: "header" | "rejected";
	/** A request failed on Zuse's side: the egress proxy refused it, or it
	 * timed out or broke before the provider answered. */
	ourSide?: boolean;
};
/** Set by the API's egress proxy on responses it produced itself. */
const EGRESS_REFUSAL_HEADER = "x-zuse-egress-refusal";
const budget = new AsyncLocalStorage<Budget>();
const MAX_BYTES = 8 * 1024 * 1024;
/**
 * Bytes one operation may send and receive upstream, across all its requests.
 * Discovery reads a server's whole tool list (initialize plus tools/list
 * pages); large MCP servers such as PostHog's exceed 8 MB in total even though
 * each response is well under the proxy's 8 MB per-response cap.
 */
const NETWORK_BYTES = 48 * 1024 * 1024;

const readWithAbort = async (
	reader: ReadableStreamDefaultReader<Uint8Array>,
	signal: AbortSignal,
): Promise<ReadableStreamReadResult<Uint8Array>> => {
	if (signal.aborted) {
		void reader.cancel().catch(() => {});
		throw signal.reason ?? new Error("Aborted");
	}
	let onAbort: (() => void) | undefined;
	try {
		return await new Promise<ReadableStreamReadResult<Uint8Array>>(
			(resolve, reject) => {
				onAbort = () => {
					void reader.cancel().catch(() => {});
					reject(signal.reason ?? new Error("Aborted"));
				};
				signal.addEventListener("abort", onAbort, { once: true });
				reader.read().then(resolve, reject);
			},
		);
	} finally {
		if (onAbort) signal.removeEventListener("abort", onAbort);
	}
};

// Bound all HTTP (including SDK transports using global fetch) through the Rust
// resolver. Credentials never reach an unchecked URL or environment proxy.
globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
	const state = budget.getStore();
	if (!state || !state.open || ++state.requests > 1100)
		throw new Error("Executor network budget exceeded");
	const request = new Request(input, init);
	const headers = [...request.headers.entries()];
	const signal =
		request.method === "DELETE" && request.headers.has("mcp-session-id")
			? AbortSignal.timeout(1000)
			: AbortSignal.any([request.signal, state.signal]);
	let body: string | null = null;
	if (request.body) {
		const reqReader = request.body.getReader();
		const chunks: Uint8Array[] = [];
		let length = 0;
		try {
			for (;;) {
				const next = await readWithAbort(reqReader, signal);
				if (next.done) break;
				if (!(next.value instanceof Uint8Array)) {
					void reqReader.cancel().catch(() => {});
					throw new Error("Executor request body must be bytes");
				}
				length += next.value.byteLength;
				state.bytes += next.value.byteLength;
				if (state.bytes > NETWORK_BYTES) {
					void reqReader.cancel().catch(() => {});
					throw new Error("Executor request budget exceeded");
				}
				chunks.push(next.value);
			}
		} finally {
			try {
				reqReader.releaseLock();
			} catch {
				// Reader may still be cancelling after abort or overflow.
			}
		}
		body = Buffer.concat(chunks, length).toString("base64");
	}
	let response: Response;
	try {
		response = await nativeFetch(proxy, {
			method: "POST",
			signal,
			headers: {
				authorization: `Bearer ${token}`,
				"content-type": "application/json",
			},
			body: JSON.stringify({
				url: request.url,
				method: request.method,
				headers,
				body,
			}),
		});
	} catch (error) {
		// The proxy didn't answer, or this operation's own deadline ended it.
		// Session cleanup and the SDK cancelling its own request say nothing.
		const cancelledByCaller = request.signal.aborted && !state.signal.aborted;
		if (request.method !== "DELETE" && !cancelledByCaller) state.ourSide = true;
		throw error;
	}
	// The proxy refused (busy) rather than relaying the provider's answer.
	if (response.status === 503 && response.headers.has(EGRESS_REFUSAL_HEADER))
		state.ourSide = true;
	// The SDK wraps tool exceptions. Keep the provider's 401 on this call's
	// budget so the outer error mapper can distinguish it from a denied action.
	if (response.status === 401 && state.adapterAuth === "header")
		state.adapterAuth = "rejected";
	// Proxy responses retain the upstream status/headers, including WWW-Authenticate.
	const reader = response.body?.getReader();
	const stream = reader
		? new ReadableStream<Uint8Array>({
				async pull(controller) {
					try {
						const next = await readWithAbort(reader, signal);
						if (next.done) {
							controller.close();
							return;
						}
						if (!(next.value instanceof Uint8Array)) {
							void reader.cancel().catch(() => {});
							controller.error(
								new Error("Executor response body must be bytes"),
							);
							return;
						}
						state.bytes += next.value.byteLength;
						if (state.bytes > NETWORK_BYTES) {
							void reader.cancel().catch(() => {});
							controller.error(new Error("Executor response budget exceeded"));
							return;
						}
						controller.enqueue(next.value);
					} catch (error) {
						controller.error(error);
					}
				},
				cancel(reason) {
					return reader.cancel(reason);
				},
			})
		: null;
	return new Response(stream, {
		status: response.status,
		headers: response.headers,
	});
}) as typeof fetch;

const aad = (id: string) => Buffer.from(`zuse-executor-state:v1:${id}`);
const state: StateCodec = {
	seal(id, plaintext) {
		const iv = randomBytes(12),
			cipher = createCipheriv("aes-256-gcm", key, iv);
		cipher.setAAD(aad(id));
		const body = Buffer.concat([cipher.update(plaintext), cipher.final()]);
		return Buffer.concat([iv, cipher.getAuthTag(), body]).toString("base64");
	},
	open(id, sealed) {
		const envelope = Buffer.from(sealed, "base64");
		const cipher = createDecipheriv(
			"aes-256-gcm",
			key,
			envelope.subarray(0, 12),
		);
		cipher.setAAD(aad(id));
		cipher.setAuthTag(envelope.subarray(12, 28));
		return Buffer.concat([
			cipher.update(envelope.subarray(28)),
			cipher.final(),
		]).toString();
	},
};
/**
 * Definitions by tenant-qualified id (sha256 of owner and definition id), so
 * one tenant's id never names another tenant's definition. Each request sets
 * the definition Rust resolved for it before using it. Bounded; an evicted
 * definition is set again by the next request that needs it.
 */
const definitions = new Map<string, EnginePlugin>();
const MAX_DEFINITIONS = 1024;
const define = (id: string, plugin: EnginePlugin) => {
	definitions.delete(id);
	definitions.set(id, plugin);
	for (const oldest of definitions.keys()) {
		if (definitions.size <= MAX_DEFINITIONS) break;
		definitions.delete(oldest);
	}
};
const openEngine = (migrate = false) =>
	createPluginEngine({
		state,
		databaseUrl,
		maxConnections,
		encryptionKey,
		credentialScope: "zuse-native-postgres-v1",
		plugin: (id) => definitions.get(id),
		fetch: globalThis.fetch,
		requestScope: {
			capture: () => budget.getStore(),
			enter: (scope, work) =>
				scope === undefined ? work() : budget.run(scope as Budget, work),
		},
		migrate,
		allowLoopbackHttp: process.env.ZUSE_EXECUTOR_TEST_LOOPBACK === "1",
	});
/** One engine, and so one connection pool, for the life of the process. */
let shared: Promise<PluginEngine> | undefined;
const sharedEngine = () => {
	if (!shared) {
		const opening = openEngine();
		shared = opening;
		opening.catch(() => {
			if (shared === opening) shared = undefined;
		});
	}
	return shared;
};
if (process.argv.includes("--migrate")) {
	const migrated = await openEngine(true);
	await migrated.close();
	process.exit(0);
}

async function serveMcp(input: any) {
	const server = new Server(
		{ name: "Zuse", version: "2.0.0" },
		{ capabilities: { tools: {} } },
	);
	const transport = new WebStandardStreamableHTTPServerTransport({
		enableJsonResponse: true,
	});
	let command: unknown;
	server.setRequestHandler(ListToolsRequestSchema, async () => ({
		tools: tools as any,
	}));
	server.setRequestHandler(CallToolRequestSchema, async ({ params }) => {
		const action = (
			{
				plugins_list: "list",
				plugins_search: "search",
				plugins_schema: "schema",
				plugins_call: "call",
			} as Record<string, string>
		)[params.name];
		const args = params.arguments ?? {};
		if (
			!action ||
			(action === "search" && typeof args.query !== "string") ||
			(["schema", "call"].includes(action) &&
				typeof args.address !== "string") ||
			(action === "call" &&
				(!args.arguments ||
					typeof args.arguments !== "object" ||
					Array.isArray(args.arguments)))
		) {
			return {
				isError: true,
				content: [{ type: "text", text: "Invalid plugin request." }],
			};
		}
		command = { ...args, action };
		return input.failed
			? {
					isError: true,
					content: [
						{
							type: "text",
							text: "Plugin request failed. Check your connection in Zuse.",
						},
					],
				}
			: {
					content: [
						{ type: "text", text: JSON.stringify(input.result ?? null) },
					],
				};
	});
	await server.connect(transport);
	try {
		const request = new Request("https://plugins.invalid/mcp", {
			method: "POST",
			headers: input.headers,
			body: JSON.stringify(input.message),
		});
		const response = await transport.handleRequest(request, {
			parsedBody: input.message,
		});
		const text = await response.text();
		return {
			status: response.status,
			body: text ? JSON.parse(text) : null,
			command,
		};
	} finally {
		await server.close();
	}
}

async function dispatch(input: any) {
	if (input.operation === "mcp") return serveMcp(input);
	if (input.operation === "validateAdapter") {
		try {
			const adapter = validateAdapter(
				input.adapter,
				process.env.ZUSE_EXECUTOR_TEST_LOOPBACK === "1",
			);
			return {
				valid: true,
				endpoint: adapter.origin + adapter.healthPath,
				tests: adapter.fixtures.length,
			};
		} catch (error) {
			return {
				valid: false,
				issue:
					error instanceof AdapterValidationError
						? error.issue
						: "invalid_definition",
				...(error instanceof AdapterValidationError &&
				error.fixtureIndex !== undefined
					? { fixtureIndex: error.fixtureIndex }
					: {}),
			};
		}
	}
	const engine = await sharedEngine();
	// Serve forwards database change notifications as an epoch.
	engine.observe(
		Number.isSafeInteger(input.epoch) && input.epoch >= 0 ? input.epoch : null,
	);
	if (input.operation === "ready") {
		await engine.ready();
		return { ready: true };
	}
	const owner = input.owner;
	if (typeof owner !== "string" || !owner) throw new Error("Invalid owner");
	// Registration uses a tenant-qualified opaque ID. The immutable definition
	// fingerprint is included in the Rust connection record and checked there.
	const definition: EnginePlugin = input.definition;
	if (definition) {
		const id = createHash("sha256")
			.update(JSON.stringify([owner, definition.id]))
			.digest("hex");
		define(id, { ...definition, id });
		input.plugin = id;
	}
	const ref: EngineConnection = input.ref;
	switch (input.operation) {
		case "prepare":
			return await engine.prepare(
				owner,
				input.subject,
				input.id,
				input.plugin,
				input.auth,
			);
		case "start":
			return await engine.start(owner, ref, input.label, input.redirectUri);
		case "submit":
			return await engine.submit(owner, ref, input.label, input.value);
		case "complete":
			return await engine.complete(owner, ref, input.callbackUrl);
		case "remove":
			return await engine.remove(owner, input.id, ref).then(() => null);
		case "list":
			return await engine.list(owner, ref);
		case "schema":
			return await engine.schema(owner, ref, input.tool);
		case "call":
			return await engine.call(owner, ref, input.tool, input.arguments);
		default:
			throw new Error("Unknown operation");
	}
}
let active = 0;
const server = createServer(async (req, res) => {
	const supplied = Buffer.from(req.headers.authorization ?? ""),
		expected = Buffer.from(`Bearer ${token}`);
	if (
		supplied.length !== expected.length ||
		!timingSafeEqual(supplied, expected) ||
		req.headers.origin ||
		req.method !== "POST"
	) {
		res.writeHead(403);
		res.end();
		return;
	}
	if (active >= 8) {
		res.writeHead(503);
		res.end();
		return;
	}
	active++;
	const abort = new AbortController();
	const timeout = setTimeout(() => abort.abort(), 60_000);
	timeout.unref();
	res.once("close", () => {
		if (!res.writableEnded) abort.abort();
	});
	const scope: Budget = {
		bytes: 0,
		requests: 0,
		signal: abort.signal,
		open: true,
	};
	try {
		let bytes = 0;
		const chunks: Buffer[] = [];
		for await (const chunk of req) {
			bytes += chunk.length;
			if (bytes > 256 * 1024) throw new Error("Request too large");
			chunks.push(chunk);
		}
		const input = JSON.parse(Buffer.concat(chunks).toString());
		(req as any).executorOperation = [
			"ready",
			"validateAdapter",
			"mcp",
			"prepare",
			"start",
			"submit",
			"complete",
			"remove",
			"list",
			"schema",
			"call",
		].includes(input.operation)
			? input.operation
			: "unknown";
		if (input.operation === "call" && input.definition?.adapter?.apiKeyHeader)
			scope.adapterAuth = "header";
		const value = await budget.run(scope, () => dispatch(input));
		const output = JSON.stringify({ ok: true, value });
		if (Buffer.byteLength(output) > MAX_BYTES)
			throw new Error("Response too large");
		res.writeHead(200, { "content-type": "application/json" });
		res.end(output);
	} catch (error: any) {
		const code =
			scope.adapterAuth === "rejected"
				? "needs_auth"
				: operationErrorCode(error, scope.ourSide === true);
		console.error(
			JSON.stringify({
				event: "executor_operation_failed",
				operation:
					typeof (req as any).executorOperation === "string"
						? (req as any).executorOperation
						: "unknown",
				tag: typeof error?._tag === "string" ? error._tag : "unknown",
				code,
				ourSide: scope.ourSide === true,
				...pluginErrorDetails(error),
			}),
		);
		res.writeHead(400, { "content-type": "application/json" });
		res.end(JSON.stringify({ ok: false, code }));
	} finally {
		scope.open = false;
		clearTimeout(timeout);
		active--;
	}
});
server.listen(0, "127.0.0.1", () => {
	console.log(JSON.stringify({ port: (server.address() as any).port }));
});
for (const signal of ["SIGTERM", "SIGINT"] as const)
	process.on(signal, async () => {
		server.close();
		await shared?.then((current) => current.close()).catch(() => undefined);
		process.exit(0);
	});
