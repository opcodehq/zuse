import type { APIRoute } from "astro";
import { HOME_MARKDOWN } from "@/lib/agent-content";
import { markdownResponse, readOnly } from "@/lib/machine-response";

// Rendered in the Worker so the cache and Vary headers match the previous site;
// the homepage middleware fetches this route for `Accept: text/markdown` on `/`.
export const prerender = false;

export const GET: APIRoute = () => markdownResponse(HOME_MARKDOWN);
export const HEAD = GET;
export const ALL: APIRoute = readOnly;
