/** A bounded HTTP adapter declaration. No source evaluation or dynamic imports. */
export type AdapterParameter = {
	kind: "string" | "number" | "integer" | "boolean" | "json";
	location: "path" | "query" | "body";
	required?: boolean;
};
export type AdapterTool = {
	name: string;
	description: string;
	method: "GET" | "POST" | "DELETE";
	path: string;
	readOnly: boolean;
	parameters: Record<string, AdapterParameter>;
};
export type HttpAdapter = {
	origin: string;
	healthPath: string;
	apiKeyHeader?: string;
	tools: AdapterTool[];
	fixtures: {
		tool: string;
		arguments: Record<string, unknown>;
		expected: AdapterRequest;
	}[];
};
export type AdapterRequest = { url: string; method: string; body?: string };
export class AdapterValidationError extends Error {
	readonly _tag = "InputInvalid";
	constructor(
		readonly issue:
			| "invalid_definition"
			| "fixture_mismatch"
			| "fixture_missing" = "invalid_definition",
		readonly fixtureIndex?: number,
	) {
		super("Invalid HTTP adapter definition or fixture");
	}
}
function fail(): never {
	throw new AdapterValidationError();
}
const record = (v: unknown): v is Record<string, unknown> =>
	!!v && typeof v === "object" && !Array.isArray(v);
const keys = (v: object, allowed: string[]) => {
	if (Object.keys(v).some((k) => !allowed.includes(k))) fail();
};
const name = (v: unknown): v is string =>
	typeof v === "string" && /^[a-zA-Z][a-zA-Z0-9_]{0,63}$/.test(v);
const validPath = (v: unknown): v is string =>
	typeof v === "string" &&
	v.length <= 2048 &&
	v.startsWith("/") &&
	!v.startsWith("//") &&
	!/[\\?#%\s]/.test(v) &&
	!v.split("/").some((s) => s === "." || s === "..");
const canonical = (v: unknown): string =>
	JSON.stringify(v, (_k, value) =>
		record(value)
			? Object.fromEntries(
					Object.entries(value).sort(([a], [b]) => a.localeCompare(b)),
				)
			: value,
	);

export function inputSchema(tool: AdapterTool) {
	return {
		type: "object",
		additionalProperties: false,
		properties: Object.fromEntries(
			Object.entries(tool.parameters).map(([key, p]) => [
				key,
				p.kind === "json" ? {} : { type: p.kind },
			]),
		),
		required: Object.entries(tool.parameters)
			.filter(([, p]) => p.required || p.location === "path")
			.map(([key]) => key),
	};
}

export function buildAdapterRequest(
	adapter: HttpAdapter,
	tool: AdapterTool,
	args: unknown,
): AdapterRequest {
	if (
		!record(args) ||
		Object.keys(args).some((k) => !Object.hasOwn(tool.parameters, k))
	)
		fail();
	let path = tool.path;
	const query = new URLSearchParams();
	const body: [string, unknown][] = [];
	for (const [key, p] of Object.entries(tool.parameters)) {
		if (!Object.hasOwn(args, key)) {
			if (p.required || p.location === "path") fail();
			else continue;
		}
		const value = args[key];
		if (p.kind === "json") {
			if (value === undefined || canonical(value).length > 128 * 1024) fail();
		} else if (
			p.kind === "integer"
				? !Number.isSafeInteger(value)
				: p.kind === "number"
					? typeof value !== "number" || !Number.isFinite(value)
					: typeof value !== p.kind
		)
			fail();
		if (p.location === "path") {
			if (value === "." || value === ".." || value === "") fail();
			path = path.split(`{${key}}`).join(encodeURIComponent(String(value)));
		} else if (p.location === "query") query.set(key, String(value));
		else body.push([key, value]);
	}
	const url = new URL(adapter.origin + path);
	url.search = query.toString();
	const result: AdapterRequest = { url: url.href, method: tool.method };
	if (body.length) result.body = JSON.stringify(Object.fromEntries(body));
	if ((result.body?.length ?? 0) > 128 * 1024) fail();
	return result;
}

/** Validate all declarations and deterministic request fixtures without contacting the provider. */
export function validateAdapter(
	value: unknown,
	allowLoopback = false,
): HttpAdapter {
	if (!record(value) || JSON.stringify(value).length > 64 * 1024) fail();
	keys(value, ["origin", "healthPath", "apiKeyHeader", "tools", "fixtures"]);
	if (typeof value.origin !== "string") fail();
	const origin = new URL(value.origin as string);
	const loopback =
		allowLoopback &&
		origin.protocol === "http:" &&
		origin.hostname === "127.0.0.1";
	if (
		(!loopback && origin.protocol !== "https:") ||
		origin.username ||
		origin.password ||
		origin.search ||
		origin.hash ||
		origin.pathname !== "/" ||
		origin.origin !== value.origin
	)
		fail();
	if (!validPath(value.healthPath) || /[{}]/.test(value.healthPath as string))
		fail();
	if (
		value.apiKeyHeader !== undefined &&
		(typeof value.apiKeyHeader !== "string" ||
			!/^[A-Za-z0-9!#$%&'*+.^_`|~-]{1,64}$/.test(value.apiKeyHeader) ||
			[
				"host",
				"connection",
				"content-type",
				"content-length",
				"transfer-encoding",
				"accept",
				"cookie",
				"proxy-authorization",
				"proxy-connection",
				"mcp-session-id",
				"mcp-protocol-version",
			].includes(value.apiKeyHeader.toLowerCase()))
	)
		fail();
	if (
		!Array.isArray(value.tools) ||
		value.tools.length < 1 ||
		value.tools.length > 32 ||
		!Array.isArray(value.fixtures) ||
		value.fixtures.length < 1 ||
		value.fixtures.length > 128
	)
		fail();
	const names = new Set<string>();
	for (const tool of value.tools as unknown[]) {
		if (!record(tool)) fail();
		keys(tool as object, [
			"name",
			"description",
			"method",
			"path",
			"readOnly",
			"parameters",
		]);
		if (
			!name(tool.name) ||
			names.has(tool.name as string) ||
			typeof tool.description !== "string" ||
			!tool.description.trim() ||
			tool.description.length > 1000 ||
			!["GET", "POST", "DELETE"].includes(String(tool.method)) ||
			typeof tool.readOnly !== "boolean" ||
			(tool.method === "DELETE" && tool.readOnly) ||
			!validPath(tool.path) ||
			!record(tool.parameters) ||
			Object.keys(tool.parameters).length > 32
		)
			fail();
		names.add(tool.name as string);
		for (const [key, p] of Object.entries(
			tool.parameters as Record<string, unknown>,
		)) {
			if (!name(key) || !record(p)) fail();
			keys(p as object, ["kind", "location", "required"]);
			if (
				!["string", "number", "integer", "boolean", "json"].includes(
					String(p.kind),
				) ||
				!["path", "query", "body"].includes(String(p.location)) ||
				(p.required !== undefined && typeof p.required !== "boolean") ||
				(p.kind === "json" && p.location !== "body") ||
				(p.location === "body" && tool.method !== "POST")
			)
				fail();
			if (p.location === "path" && !(tool.path as string).includes(`{${key}}`))
				fail();
		}
		const remaining = (tool.path as string).replace(
			/\{([A-Za-z][A-Za-z0-9_]{0,63})\}/g,
			(_match, key: string) =>
				(tool.parameters as Record<string, AdapterParameter>)[key]?.location ===
				"path"
					? "x"
					: "{",
		);
		if (/[{}]/.test(remaining)) fail();
	}
	const adapter = value as unknown as HttpAdapter;
	const covered = new Set<string>();
	for (const [index, fixture] of adapter.fixtures.entries()) {
		if (!record(fixture)) fail();
		keys(fixture, ["tool", "arguments", "expected"]);
		const tool = adapter.tools.find((t) => t.name === fixture.tool);
		if (!tool || !record(fixture.expected))
			throw new AdapterValidationError("fixture_mismatch", index);
		keys(fixture.expected, ["url", "method", "body"]);
		const normalize = (request: AdapterRequest) => ({
			...request,
			...(request.body === undefined
				? {}
				: { body: JSON.parse(request.body) as unknown }),
		});
		if (
			canonical(
				normalize(buildAdapterRequest(adapter, tool, fixture.arguments)),
			) !== canonical(normalize(fixture.expected))
		)
			throw new AdapterValidationError("fixture_mismatch", index);
		covered.add(fixture.tool);
	}
	if (adapter.tools.some((t) => !covered.has(t.name)))
		throw new AdapterValidationError("fixture_missing");
	return adapter;
}

export async function callAdapter(
	adapter: HttpAdapter,
	tool: AdapterTool,
	args: unknown,
	headers: Record<string, string>,
	signal: AbortSignal,
	fetcher: typeof fetch,
) {
	const request = buildAdapterRequest(adapter, tool, args);
	const response = await fetcher(request.url, {
		method: request.method,
		headers: {
			...headers,
			...(request.body ? { "Content-Type": "application/json" } : {}),
		},
		...(request.body ? { body: request.body } : {}),
		signal,
		redirect: "error",
	});
	if (!response.ok)
		throw new Error(
			response.status === 401
				? "Adapter authentication rejected"
				: "Adapter request failed",
		);
	return response.status === 204 || response.status === 205
		? null
		: response.json();
}
