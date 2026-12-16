import type { APIRoute } from "astro";
import { markdownResponse } from "@/lib/machine-response";
import { pricingMarkdown } from "@/lib/pricing-markdown";

/** Prerendered to /pricing.md. */
export const GET: APIRoute = () => markdownResponse(pricingMarkdown());
