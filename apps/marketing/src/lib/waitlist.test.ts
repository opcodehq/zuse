import { describe, expect, it, vi } from "vitest";
import { registerWaitlistInterest } from "./waitlist";

const request = (body: string, contentType = "application/json") =>
	new Request("https://www.zuse.sh/api/waitlist", {
		method: "POST",
		headers: { "Content-Type": contentType },
		body,
	});

const errorCode = async (response: Response) => ((await response.json()) as { error: { code: string } }).error.code;

describe("waitlist registration", () => {
	it("only accepts JSON", async () => {
		const response = await registerWaitlistInterest(request("email=a@b.co", "text/plain"), "https://hook.test");
		expect(response.status).toBe(415);
		expect(response.headers.get("cache-control")).toBe("no-store");
		expect(await errorCode(response)).toBe("UNSUPPORTED_MEDIA_TYPE");
	});

	it("accepts a JSON media type with parameters", async () => {
		const fetchImpl = vi.fn(async () => new Response(null, { status: 200 }));
		const response = await registerWaitlistInterest(
			request('{"email":"dev@example.com"}', "Application/JSON; charset=utf-8"),
			"https://hook.test",
			fetchImpl,
		);
		expect(response.status).toBe(200);
	});

	it("rejects invalid JSON and invalid emails", async () => {
		expect(await errorCode(await registerWaitlistInterest(request("{"), "https://hook.test"))).toBe("INVALID_JSON");
		for (const email of ["", "not-an-email", 42, `${"a".repeat(250)}@b.co`]) {
			const response = await registerWaitlistInterest(request(JSON.stringify({ email })), "https://hook.test");
			expect(response.status).toBe(400);
			expect(await errorCode(response)).toBe("INVALID_EMAIL");
		}
	});

	it("reports 503 when no webhook is configured", async () => {
		vi.spyOn(console, "error").mockImplementation(() => {});
		const response = await registerWaitlistInterest(request('{"email":"dev@example.com"}'), undefined);
		expect(response.status).toBe(503);
		expect(await errorCode(response)).toBe("SERVICE_UNAVAILABLE");
	});

	it("forwards the signup to the webhook", async () => {
		const fetchImpl = vi.fn(async (_url: string | URL | Request, _init?: RequestInit) => new Response("ok"));
		const response = await registerWaitlistInterest(
			request('{"email":"dev@example.com"}'),
			"https://hook.test/waitlist",
			fetchImpl as typeof fetch,
		);
		expect(response.status).toBe(200);
		expect(await response.json()).toEqual({ ok: true });
		const [url, init] = fetchImpl.mock.calls[0];
		expect(url).toBe("https://hook.test/waitlist");
		expect(init?.method).toBe("POST");
		expect(JSON.parse(String(init?.body))).toMatchObject({ email: "dev@example.com", source: "zuse-cloud-waitlist" });
	});

	it("reports 502 when the webhook fails or is unreachable", async () => {
		vi.spyOn(console, "error").mockImplementation(() => {});
		for (const fetchImpl of [
			async () => new Response("no", { status: 500 }),
			async () => {
				throw new Error("offline");
			},
		]) {
			const response = await registerWaitlistInterest(
				request('{"email":"dev@example.com"}'),
				"https://hook.test",
				fetchImpl as typeof fetch,
			);
			expect(response.status).toBe(502);
			expect(await errorCode(response)).toBe("UPSTREAM_ERROR");
		}
	});
});
