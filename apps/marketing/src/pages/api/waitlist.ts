import type { APIRoute } from "astro";
import { methodNotAllowed, preflightResponse } from "@/lib/api-method";
import { registerWaitlistInterest } from "@/lib/waitlist";

export const prerender = false;

// WAITLIST_WEBHOOK_URL is a Worker secret or variable; with nodejs_compat and a
// compatibility date after 2025-04-01 the Worker exposes it on process.env.
export const POST: APIRoute = ({ request }) =>
	registerWaitlistInterest(request, process.env.WAITLIST_WEBHOOK_URL);

const unsupportedMethod: APIRoute = () => methodNotAllowed(["POST"]);

export const GET = unsupportedMethod;
export const PUT = unsupportedMethod;
export const PATCH = unsupportedMethod;
export const DELETE = unsupportedMethod;
export const OPTIONS: APIRoute = () => preflightResponse(["POST"]);
