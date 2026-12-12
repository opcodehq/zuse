/** Headers the previous site sent with its Markdown machine routes. */
export const markdownResponse = (body: string) =>
	new Response(body, {
		headers: {
			"Cache-Control": "public, max-age=0, s-maxage=3600",
			"Content-Type": "text/markdown; charset=utf-8",
			Vary: "Accept",
		},
	});

/** Other methods on a read-only route: an empty 405, as the previous site sent. */
export const readOnly = () => new Response(null, { status: 405 });
