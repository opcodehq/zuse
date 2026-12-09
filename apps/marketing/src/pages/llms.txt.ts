import type { APIRoute } from "astro";
import { LLMS_TEXT } from "@/lib/agent-content";
import { markdownResponse, readOnly } from "@/lib/machine-response";

export const prerender = false;

export const GET: APIRoute = () => markdownResponse(LLMS_TEXT);
export const HEAD = GET;
export const ALL: APIRoute = readOnly;
