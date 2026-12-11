import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { TRANSLATED_LOCALES } from "@/lib/localized-pages";
import { englishMarketingCopy, marketingCopy, textOnly, translationFile } from "./marketing-copy";

/** Every string in `value`, keyed by its path. */
function strings(value: unknown, path = "$", out = new Map<string, string>()) {
	if (typeof value === "string") out.set(path, value);
	else if (Array.isArray(value)) value.forEach((item, i) => strings(item, `${path}[${i}]`, out));
	else if (value && typeof value === "object") for (const [k, v] of Object.entries(value)) strings(v, `${path}.${k}`, out);
	return out;
}

const placeholders = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort().join(",");
const english = strings(textOnly(englishMarketingCopy()));

describe("marketing copy", () => {
	it("keeps the English source file in sync with lib/pages.ts and the stories", () => {
		const file = JSON.parse(readFileSync(new URL("../../i18n/locales/en/marketing/pages.json", import.meta.url), "utf8"));
		expect(file, "run `bun run copy:marketing`").toEqual(textOnly(englishMarketingCopy()));
	});

	for (const locale of TRANSLATED_LOCALES) {
		it(`has every string in ${locale}, with the same placeholders and nothing extra`, () => {
			const translated = strings(translationFile(locale));
			const missing = [...english.keys()].filter((path) => !translated.get(path)?.trim());
			const extra = [...translated.keys()].filter((path) => !english.has(path));
			const broken = [...english].filter(([path, text]) => translated.has(path) && placeholders(text) !== placeholders(translated.get(path) ?? ""));
			expect(missing, `${locale} is missing strings`).toEqual([]);
			expect(extra, `${locale} has strings English doesn't`).toEqual([]);
			expect(broken.map(([path]) => path), `${locale} changed placeholders`).toEqual([]);
		});
	}

	it("never translates data fields", () => {
		const en = englishMarketingCopy();
		const fr = marketingCopy("fr");
		expect(fr.pages.product.cloud.slug).toBe(en.pages.product.cloud.slug);
		expect(fr.pages.product.cloud.related).toEqual(en.pages.product.cloud.related);
		expect(fr.groups.product.map((g) => g.slugs)).toEqual(en.groups.product.map((g) => g.slugs));
		const whos = (copy: typeof en) => Object.values(copy.stories.product).flatMap((s) => s.stories.flatMap((st) => (st.scene.kind === "thread" ? st.scene.messages.map((m) => m.who) : [])));
		expect(whos(fr)).toEqual(whos(en));
	});
});
