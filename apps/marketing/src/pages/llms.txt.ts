import type { APIRoute } from "astro";
import { llmsText } from "@/lib/agent-content";
import { getPosts } from "@/lib/blog";
import { markdownResponse, readOnly } from "@/lib/machine-response";

export const prerender = false;

export const GET: APIRoute = async () => markdownResponse(llmsText(await getPosts()));
export const HEAD = GET;
export const ALL: APIRoute = readOnly;
