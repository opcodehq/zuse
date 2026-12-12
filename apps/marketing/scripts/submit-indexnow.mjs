import { readFile } from "node:fs/promises";

const origin = "https://www.zuse.sh";
const key = (await readFile(new URL("../public/indexnow-key.txt", import.meta.url), "utf8")).trim();
const submit = process.argv.includes("--submit");

async function getText(url) {
	const response = await fetch(url, { signal: AbortSignal.timeout(15000) });
	if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
	return response.text();
}

// Read the deployed sitemap so unpublished pages are never submitted.
const sitemap = await getText(`${origin}/sitemap.xml`);
const urlList = [...new Set(Array.from(sitemap.matchAll(/<loc>([^<]+)<\/loc>/g), (match) => match[1]))];
if (!urlList.length) throw new Error("The live sitemap contains no URLs.");
for (const url of urlList) {
	if (new URL(url).origin !== origin) throw new Error(`Unexpected sitemap origin: ${url}`);
}

if (!submit) {
	console.log(`Dry run: ${urlList.length} canonical URLs. Add --submit after deployment to notify IndexNow.`);
} else {
	const keyLocation = `${origin}/indexnow-key.txt`;
	if ((await getText(keyLocation)).trim() !== key) {
		throw new Error("Deploy the matching public IndexNow key before submitting URLs.");
	}
	for (let offset = 0; offset < urlList.length; offset += 10000) {
		const response = await fetch("https://api.indexnow.org/indexnow", {
			method: "POST",
			headers: { "Content-Type": "application/json" },
			body: JSON.stringify({ host: new URL(origin).host, key, keyLocation, urlList: urlList.slice(offset, offset + 10000) }),
			signal: AbortSignal.timeout(15000),
		});
		if (!response.ok) throw new Error(`IndexNow: HTTP ${response.status} ${await response.text()}`);
	}
	console.log(`IndexNow accepted ${urlList.length} URLs; indexing is decided by the search engines.`);
}
