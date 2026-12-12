import type { APIRoute } from "astro";
import { robotsText } from "@/lib/robots";

// Cloudflare prepends its managed content-signal rules at the edge.
export const GET: APIRoute = () =>
	new Response(robotsText(), { headers: { "Content-Type": "text/plain; charset=utf-8" } });
