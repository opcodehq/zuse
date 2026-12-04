import { AsyncLocalStorage } from "node:async_hooks";
import { readdirSync, readFileSync } from "node:fs";
import { vi } from "vitest";

Object.defineProperty(globalThis, "AsyncLocalStorage", {
	value: AsyncLocalStorage,
	configurable: true,
	writable: true,
});

vi.mock("@/lib/source", () => ({
	blog: {
		getPages: () =>
			readdirSync(new URL("../content/blog/", import.meta.url))
				.filter((name) => name.endsWith(".mdx"))
				.map((name) => {
					const source = readFileSync(
						new URL(`../content/blog/${name}`, import.meta.url),
						"utf8",
					);
					const canonicalUrl = source.match(
						/^canonicalUrl:\s*"?([^"\n]+)"?\s*$/m,
					)?.[1];
					return {
						url: `/blog/${name.slice(0, -4)}`,
						data: canonicalUrl ? { canonicalUrl } : {},
					};
				}),
	},
}));
