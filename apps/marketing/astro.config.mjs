import cloudflare from "@astrojs/cloudflare";
import mdx from "@astrojs/mdx";
import react from "@astrojs/react";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "astro/config";

export default defineConfig({
	site: "https://www.zuse.sh",
	adapter: cloudflare({ imageService: "passthrough" }),
	integrations: [react(), mdx()],
	devToolbar: { enabled: false },
	// Pages are served without a trailing slash (/blog, not /blog/), as before.
	trailingSlash: "never",
	build: { format: "file" },
	markdown: {
		shikiConfig: { themes: { light: "github-light", dark: "github-dark" } },
	},
	// The changelog page reads the repository's root CHANGELOG.md.
	vite: {
		plugins: [tailwindcss()],
		server: { fs: { allow: ["../.."] } },
		// Keep the environment variable names the deploy already sets.
		envPrefix: ["PUBLIC_", "NEXT_PUBLIC_"],
	},
});
