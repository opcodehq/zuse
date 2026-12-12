import { defineMiddleware } from "astro:middleware";
import { NOT_FOUND_MARKDOWN } from "@/lib/agent-content";
import { appendVary, negotiateContent } from "@/lib/content-negotiation";

// What the previous site's proxy did for pages rendered in the Worker. Static
// pages are served straight from assets, so their headers live in
// public/_headers; the homepage and the 404 page render here.

const MARKDOWN_ALTERNATE = '</home.md>; rel="alternate"; type="text/markdown"';
const READS = new Set(["GET", "HEAD"]);

export const onRequest = defineMiddleware(async (context, next) => {
	const { request, url } = context;
	const accept = request.headers.get("accept");

	if (url.pathname === "/" && READS.has(request.method)) {
		const representation = negotiateContent(accept);
		if (representation === "markdown") {
			const response = await fetch(new URL("/home.md", url));
			return withNegotiation(new Response(response.body, response));
		}
		if (representation === "unsupported") {
			return Response.json(
				{
					error: {
						code: "NOT_ACCEPTABLE",
						message: "The homepage is available as HTML or Markdown.",
						resolution: "Send Accept: text/html or Accept: text/markdown.",
					},
				},
				{
					status: 406,
					headers: { "Cache-Control": "no-store", Vary: "Accept, Accept-Encoding", Link: MARKDOWN_ALTERNATE },
				},
			);
		}
		const response = await next();
		response.headers.set("Accept-CH", "Sec-CH-UA-Arch");
		return withNegotiation(response);
	}

	const response = await next();
	if (response.status === 404 && READS.has(request.method) && negotiateContent(accept) === "markdown") {
		return new Response(NOT_FOUND_MARKDOWN, {
			status: 404,
			headers: {
				"Cache-Control": "no-store",
				"Content-Type": "text/markdown; charset=utf-8",
				Vary: "Accept, Accept-Encoding",
			},
		});
	}
	response.headers.set("Accept-CH", "Sec-CH-UA-Arch");
	return response;
});

function withNegotiation(response: Response) {
	response.headers.set("Vary", appendVary(appendVary(response.headers.get("Vary"), "Accept"), "Accept-Encoding"));
	response.headers.set("Link", MARKDOWN_ALTERNATE);
	return response;
}
