import type { APIRoute } from "astro";

export const GET: APIRoute = () =>
	new Response(
		JSON.stringify({
			name: "Zuse",
			short_name: "Zuse",
			description: "Open-source AI interns and coding-agent workspace for engineering teams.",
			start_url: "/",
			display: "standalone",
			background_color: "#101010",
			theme_color: "#e6f451",
			icons: [{ src: "/app-icon.png", sizes: "1024x1024", type: "image/png" }],
		}),
		{ headers: { "Content-Type": "application/manifest+json" } },
	);
