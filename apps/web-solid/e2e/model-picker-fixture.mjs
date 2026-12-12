import { build, preview } from "vite";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { openBrowser } from "./harness.mjs";
const root = new URL("..", import.meta.url).pathname;

export async function openPickerFixture(options) {
  const outDir = mkdtempSync(join(tmpdir(), "zuse-model-picker-"));
  const config = { root, configFile: `${root}/vite.config.ts`, logLevel: "error" };
  let server, page;
  const close = async () => {
    await page?.close();
    if (server) await new Promise(resolve => server.httpServer.close(resolve));
    rmSync(outDir, { recursive: true, force: true });
  };
  try {
    await build({ ...config, build: { outDir, rolldownOptions: { input: `${root}/e2e/web-parity/fixture.html` } } });
    server = await preview({ ...config, build: { outDir }, preview: { host: "127.0.0.1", port: 0 } });
    page = await openBrowser(`http://127.0.0.1:${server.httpServer.address().port}/e2e/web-parity/fixture.html`, options);
    await page.waitFor("!!window.parity");
    return { page, close };
  } catch (error) {
    await close();
    throw error;
  }
}
