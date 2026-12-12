#!/usr/bin/env node
// Prepare deterministic sidecars before Trunk publishes its staging directory.
import fs from 'node:fs';
import path from 'node:path';
import {gzipSync, brotliCompressSync, constants} from 'node:zlib';

const directory = process.argv[2] ?? process.env.TRUNK_STAGING_DIR;
if (!directory || !fs.statSync(directory).isDirectory()) throw new Error('Missing browser build directory');
const files = [];
function visit(directory) {
  for (const entry of fs.readdirSync(directory, {withFileTypes:true})) {
    const file = path.join(directory, entry.name);
    if (entry.isDirectory()) visit(file);
    else if (entry.isFile() && !/\.(gz|br)$/.test(entry.name) && entry.name !== 'network-budget.json') files.push(file);
  }
}
visit(directory);
const assets = [];
for (const file of files.sort()) {
  const raw = fs.readFileSync(file);
  const compressible = /\.(wasm|js|mjs|css|html|json|svg|ttf|otf|woff)$/.test(file);
  const encodings = {
    gzip: compressible ? gzipSync(raw, {level:9}) : raw,
    brotli: compressible ? brotliCompressSync(raw, {params:{[constants.BROTLI_PARAM_QUALITY]:11}}) : raw,
  };
  const relative = path.relative(directory, file).split(path.sep).join('/');
  const asset = {path:relative, rawBytes:raw.length};
  for (const [encoding, compressed] of Object.entries(encodings)) {
    const sidecar = file + (encoding === 'gzip' ? '.gz' : '.br');
    if (compressed.length < raw.length) fs.writeFileSync(sidecar, compressed);
    else fs.rmSync(sidecar, {force:true});
    asset[encoding + 'Bytes'] = Math.min(raw.length, compressed.length);
  }
  assets.push(asset);
  console.log(`${asset.path}: raw ${asset.rawBytes}, gzip ${asset.gzipBytes}, brotli ${asset.brotliBytes} bytes`);
}
const totalBrotliBytes = assets.reduce((sum, asset) => sum + asset.brotliBytes, 0);
const bootBrotliBytes = assets
  .filter((asset) => !asset.path.startsWith('fonts/languages/'))
  .reduce((sum, asset) => sum + asset.brotliBytes, 0);
const totalGzipBytes = assets.reduce((sum, asset) => sum + asset.gzipBytes, 0);
// What a first visit downloads (everything except the per-language fonts,
// which load only when a CJK or Korean locale needs them). 0.28.0 measured
// 5,269,743 Brotli bytes at boot.
const budget = Number(process.env.ZUSE_WEB_MAX_BOOT_BROTLI_BYTES ?? 6 * 1024 * 1024);
if (!Number.isFinite(budget) || budget <= 0) throw new Error('Invalid ZUSE_WEB_MAX_BOOT_BROTLI_BYTES');
// Every asset including the lazy language fonts (~5.8 MB of CJK/Korean
// fonts and fallbacks). 0.28.0 measured 11,051,761 Brotli bytes in total.
const totalBudget = Number(process.env.ZUSE_WEB_MAX_BROTLI_BYTES ?? 12 * 1024 * 1024);
if (!Number.isFinite(totalBudget) || totalBudget <= 0) throw new Error('Invalid ZUSE_WEB_MAX_BROTLI_BYTES');
console.log(`Total transfer: boot ${bootBrotliBytes} brotli bytes, all ${totalBrotliBytes} brotli bytes`);
fs.writeFileSync(path.join(directory,'network-budget.json'), JSON.stringify({
  version:1, assets, bootBrotliBytes, totalBrotliBytes, totalGzipBytes,
  // Transfer-only estimate; excludes latency, compilation and first paint.
  secondsAt400Kbps:bootBrotliBytes / 50000,
  maxReleaseBootBrotliBytes:budget,
  maxReleaseBrotliBytes:totalBudget,
},null,2) + '\n');
if (process.env.TRUNK_PROFILE === 'release' && bootBrotliBytes > budget) {
  throw new Error(`Browser boot transfer budget exceeded: ${bootBrotliBytes} > ${budget} bytes. Inspect network-budget.json.`);
}
if (process.env.TRUNK_PROFILE === 'release' && totalBrotliBytes > totalBudget) {
  throw new Error(`Browser transfer budget exceeded: ${totalBrotliBytes} > ${totalBudget} bytes. Inspect network-budget.json.`);
}
