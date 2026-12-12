import { expect, test } from "bun:test";
import headerCases from "../../../crates/mcp/src/plugin-header-cases.json";
import schema from "../../../crates/mcp/src/plugin-adapter-schema.json";
import {
	buildAdapterRequest,
	callAdapter,
	type HttpAdapter,
	validateAdapter,
} from "./adapter.ts";

export const fixture = (): HttpAdapter => ({
	origin: "https://api.example.com",
	healthPath: "/me",
	apiKeyHeader: "Authorization",
	tools: [
		{
			name: "read_report",
			description: "Read one report",
			method: "GET",
			path: "/reports/{id}",
			readOnly: true,
			parameters: {
				id: { kind: "string", location: "path" },
				limit: { kind: "integer", location: "query" },
			},
		},
		{
			name: "create_report",
			description: "Create a report",
			method: "POST",
			path: "/reports",
			readOnly: false,
			parameters: {
				title: { kind: "string", location: "body", required: true },
				filters: { kind: "json", location: "body" },
			},
		},
	],
	fixtures: [
		{
			tool: "read_report",
			arguments: { id: "a/b?c", limit: 3 },
			expected: {
				url: "https://api.example.com/reports/a%2Fb%3Fc?limit=3",
				method: "GET",
			},
		},
		{
			tool: "create_report",
			arguments: { title: "My report", filters: { date: [1, 2] } },
			expected: {
				url: "https://api.example.com/reports",
				method: "POST",
				body: '{"title":"My report","filters":{"date":[1,2]}}',
			},
		},
	],
});

test("all tools must have passing request fixtures, without network or credentials", () => {
	expect(validateAdapter(fixture())).toEqual(fixture());
	const missing = fixture();
	missing.fixtures.pop();
	expect(() => validateAdapter(missing)).toThrow();
	const wrong = fixture();
	wrong.fixtures[0].expected.url = "https://elsewhere.example.com";
	expect(() => validateAdapter(wrong)).toThrow();
});

test("declarations cannot redirect credentials through origins, headers, paths, or schema tricks", () => {
	for (const origin of [
		"http://api.example.com",
		"https://key@api.example.com",
		"https://api.example.com/",
		"https://api.example.com?key=secret",
	]) {
		expect(() => validateAdapter({ ...fixture(), origin })).toThrow();
	}
	for (const path of [
		"//elsewhere.example.com",
		"/../admin",
		"/x?key=secret",
		"/%2e%2e/admin",
		"/{missing}",
		"/x\\admin",
	]) {
		const value = fixture();
		value.tools[0].path = path;
		expect(() => validateAdapter(value)).toThrow();
	}
	for (const header of [
		"Host",
		"Cookie",
		"Content-Type",
		"Authorization\r\nInjected",
	])
		expect(() =>
			validateAdapter({ ...fixture(), apiKeyHeader: header }),
		).toThrow();
	expect(() => validateAdapter({ ...fixture(), source: "anything" })).toThrow();
	const duplicate = fixture();
	duplicate.tools.push(duplicate.tools[0]);
	expect(() => validateAdapter(duplicate)).toThrow();
	const queryJson = fixture();
	queryJson.tools[0].parameters.limit.kind = "json";
	expect(() => validateAdapter(queryJson)).toThrow();
});

test("invalid invocation fails before sending any request", async () => {
	const adapter = fixture();
	for (const args of [
		{},
		{ id: ".." },
		{ id: "x", limit: 1.5 },
		{ id: "x", limit: "5" },
		{ id: "x", extra: true },
	])
		expect(() =>
			buildAdapterRequest(adapter, adapter.tools[0], args),
		).toThrow();
	let calls = 0;
	const fetcher = (async () => {
		calls++;
		return Response.json({});
	}) as typeof fetch;
	await expect(
		callAdapter(
			adapter,
			adapter.tools[0],
			{},
			{},
			new AbortController().signal,
			fetcher,
		),
	).rejects.toThrow();
	expect(calls).toBe(0);
});

test("only the approved origin gets credentials; redirects and HTTP failures are not replayed", async () => {
	const adapter = fixture();
	let calls = 0;
	const fetcher = (async (url: string | URL | Request, init?: RequestInit) => {
		calls++;
		expect(String(url)).toBe("https://api.example.com/reports/x");
		expect(init?.headers).toEqual({ Authorization: "Bearer fixture-key" });
		expect(init?.redirect).toBe("error");
		return new Response("secret provider response", { status: 401 });
	}) as typeof fetch;
	await expect(
		callAdapter(
			adapter,
			adapter.tools[0],
			{ id: "x" },
			{ Authorization: "Bearer fixture-key" },
			new AbortController().signal,
			fetcher,
		),
	).rejects.toThrow("Adapter authentication rejected");
	expect(calls).toBe(1);
});

test("JSON results and body mappings are preserved", async () => {
	const adapter = fixture();
	const fetcher = (async (_url: unknown, init?: RequestInit) => {
		expect(init?.body).toBe('{"title":"A"}');
		expect(init?.headers).toEqual({ "Content-Type": "application/json" });
		return Response.json({ id: 42 });
	}) as typeof fetch;
	expect(
		await callAdapter(
			adapter,
			adapter.tools[1],
			{ title: "A" },
			{},
			new AbortController().signal,
			fetcher,
		),
	).toEqual({ id: 42 });
});

test("successful empty responses do not turn completed mutations into failures", async () => {
	const adapter = fixture();
	const fetcher = (async () =>
		new Response(null, { status: 204 })) as typeof fetch;
	expect(
		await callAdapter(
			adapter,
			adapter.tools[1],
			{ title: "A" },
			{},
			new AbortController().signal,
			fetcher,
		),
	).toBeNull();
});

test("JSON request fixture comparisons ignore object key order across persisted definitions", () => {
	const adapter = fixture();
	adapter.fixtures[1].expected.body =
		'{"filters":{"date":[1,2]},"title":"My report"}';
	expect(validateAdapter(adapter)).toEqual(adapter);
});

test("credential headers match the Rust contract and advertised limits", () => {
	const rule = schema.properties.adapter.properties.apiKeyHeader;
	for (const { header, valid } of headerCases) {
		const validate = () =>
			validateAdapter({ ...fixture(), apiKeyHeader: header });
		if (valid) expect(validate).not.toThrow();
		else expect(validate).toThrow();
		const wellFormed =
			header.length >= rule.minLength &&
			header.length <= rule.maxLength &&
			new RegExp(rule.pattern).test(header);
		if (valid) expect(wellFormed).toBe(true);
		else if (wellFormed)
			expect(rule.description.toLowerCase()).toContain(header.toLowerCase());
	}
});

test("DELETE operations cannot be advertised as retryable reads", () => {
	const adapter = fixture();
	adapter.tools[0].method = "DELETE";
	expect(() => validateAdapter(adapter)).toThrow();
});
