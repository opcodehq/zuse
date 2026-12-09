/**
 * Writes the English text of the product and use-case pages, menus and
 * /developers to i18n/locales/en/marketing/pages.json: the file translators
 * copy to i18n/locales/<locale>/marketing/pages.json. See lib/copy/marketing-copy.ts.
 */
import { mkdirSync, writeFileSync } from "node:fs";
import { englishMarketingCopy, textOnly } from "../src/lib/copy/marketing-source";

const out = new URL("../src/i18n/locales/en/marketing/pages.json", import.meta.url);
mkdirSync(new URL(".", out), { recursive: true });
writeFileSync(out, `${JSON.stringify(textOnly(englishMarketingCopy()), null, "\t")}\n`);
console.log(`Wrote ${out.pathname}`);
