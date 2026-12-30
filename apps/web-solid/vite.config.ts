import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
// @ts-expect-error The build-only asset loader is JavaScript.
import { nativeIconsPlugin } from "./scripts/native-assets.mjs";
import solid from "@solidjs/vite-plugin";

const repo = fileURLToPath(new URL("../..", import.meta.url));

/** The page around an MCP server's view. A file of its own, because the app's script policy would block the view's scripts. */
const mcpViewPage = () => readFileSync(`${repo}/crates/mcp-apps/src/shell.html`, "utf8");
const mcpView: Plugin = {
  name: "mcp-view",
  configureServer: server => void server.middlewares.use(`${server.config.base}mcp-view.html`, (_, response) => void response.setHeader("content-type", "text/html").end(mcpViewPage())),
  generateBundle() {
    this.emitFile({ type: "asset", fileName: "mcp-view.html", source: mcpViewPage() });
  },
};

export default defineConfig({
  define: { __APP_VERSION__: JSON.stringify(readFileSync(new URL("../../Cargo.toml", import.meta.url), "utf8").match(/^version = "([^"]+)"/m)?.[1] ?? "unknown") },
  base: process.env.ZUSE_WEB_BASE ?? "/",
  plugins: [mcpView, nativeIconsPlugin(), solid({ dev: process.env.ZUSE_SOLID_DEV === "1" ? true : undefined })],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)), "@repo": repo } },
  // Desktop fonts and icons are read straight from crates/ui/assets.
  server: { fs: { allow: [repo] } },
  // The code highlighter's worker loads grammars on demand, which needs module workers.
  worker: { format: "es", rolldownOptions: { output: { hashCharacters: "hex" } } },
  build: {
    minify: process.env.ZUSE_SOLID_DEV === "1" ? false : undefined,
    outDir: process.env.ZUSE_WEB_OUT ?? fileURLToPath(new URL("../../dist/web-solid", import.meta.url)),
    emptyOutDir: true,
    target: "es2022",
    // Hex hashes match the fingerprint check in crates/serve/src/assets.rs,
    // so the hosted server gives these files immutable caching.
    rolldownOptions: {
      // `share.html` is the page a chat link opens (see cloudflare/worker.js).
      input: ["index.html", "share.html"].map(page => fileURLToPath(new URL(page, import.meta.url))),
      output: { hashCharacters: "hex" },
    },
  },
});
