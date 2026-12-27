// Bundles the desktop service of opcodehq/computer-use into one file. Run in its checkout.
// Its MCP command and JPEG encoder are not used here, so what they import stays out.
import { build } from 'esbuild';
import { readFile } from 'node:fs/promises';
const notice = `/* Includes zod.\n${await readFile('node_modules/zod/LICENSE', 'utf8')}*/`;
await build({
  entryPoints: ['src/desktop/cli.ts'], outfile: process.argv[2], bundle: true,
  platform: 'node', format: 'esm', target: 'node22',
  external: ['sharp', '@modelcontextprotocol/*'], banner: { js: notice },
});
