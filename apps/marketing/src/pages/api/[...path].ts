import type { APIRoute } from "astro";
import { jsonError } from "@/lib/api-error";

export const prerender = false;

/** Any /api path without its own route: a JSON 404 that points at the public API surface. */
export const ALL: APIRoute = () =>
	jsonError(
		404,
		"NOT_FOUND",
		"The requested Zuse API endpoint does not exist.",
		"Read /openapi.json for the complete public API surface.",
	);
