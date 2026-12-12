import type { APIRoute } from "astro";
import { getPosts } from "@/lib/blog";
import { llmsFullText } from "@/lib/llms-full";
import { markdownResponse, readOnly } from "@/lib/machine-response";

export const prerender = false;

export const GET: APIRoute = async () => markdownResponse(llmsFullText(await getPosts()));
export const HEAD = GET;
export const ALL: APIRoute = readOnly;
