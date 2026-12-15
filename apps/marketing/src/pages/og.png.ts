import type { APIRoute } from "astro";
import { pngResponse, renderSiteOgPng } from "@/lib/og/render";

/** The site-wide 1200×630 share card, prerendered to /og.png. */
export const GET: APIRoute = async () => pngResponse(await renderSiteOgPng());
