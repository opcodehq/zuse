import cloudflare from "@astrojs/cloudflare";
import mdx from "@astrojs/mdx";
import react from "@astrojs/react";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "astro/config";
import { readReleaseForBuild } from "./src/lib/latest-release.ts";

/** Gives /download the current installers, for when GitHub refuses to answer. */
function latestRelease() {
	const id = "\0virtual:latest-release";
	let isBuild = false;
	let release;
	return {
		name: "latest-release",
		configResolved(config) {
			isBuild = config.command === "build";
		},
		resolveId: (source) => (source === "virtual:latest-release" ? id : undefined),
		async load(loading) {
			if (loading !== id) return;
			release ??= isBuild ? readReleaseForBuild() : Promise.resolve(null);
			const found = await release;
			if (isBuild && !found)
				this.warn("No release found on GitHub, so /download has no built-in backup.");
			return `export default ${JSON.stringify(found)}`;
		},
	};
}

export default defineConfig({
	site: "https://www.zuse.sh",
	adapter: cloudflare({ imageService: "passthrough" }),
	// The site keeps no sessions; without this the adapter asks Cloudflare for a SESSION KV namespace.
	session: false,
	integrations: [react(), mdx()],
	devToolbar: { enabled: false },
	// Pages are served without a trailing slash (/blog, not /blog/), as before.
	trailingSlash: "never",
	build: { format: "file", inlineStylesheets: "always" },
	markdown: {
		shikiConfig: { themes: { light: "github-light", dark: "github-dark" } },
	},
	// The changelog page reads the repository's root CHANGELOG.md.
	vite: {
		plugins: [tailwindcss(), latestRelease()],
		build: { target: "es2022" },
		server: { fs: { allow: ["../.."] } },
		// Keep the environment variable names the deploy already sets.
		envPrefix: ["PUBLIC_", "NEXT_PUBLIC_"],
	},
});
