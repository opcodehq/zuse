import type { APIRoute } from "astro";
import { LANGUAGE_COOKIE, LANGUAGE_COOKIE_MAX_AGE } from "@/lib/language-preference";

export const prerender = false;

/** English lives at `/`. `/en` remembers the choice and sends the visitor home. */
export const GET: APIRoute = ({ url, cookies }) => {
	cookies.set(LANGUAGE_COOKIE, "en", {
		path: "/",
		maxAge: LANGUAGE_COOKIE_MAX_AGE,
		sameSite: "lax",
		secure: url.protocol === "https:",
	});
	return new Response(null, {
		status: 307,
		headers: { Location: new URL("/", url).toString(), "Cache-Control": "private, no-store" },
	});
};
