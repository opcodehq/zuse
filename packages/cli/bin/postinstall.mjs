#!/usr/bin/env node
import { ensureInstalled, formatError, loadRelease, resolvePlatform } from '../lib/install.mjs';

if (process.env.ZUSE_SKIP_DOWNLOAD === '1') {
  process.exit(0);
}

try {
  const release = await loadRelease();
  const platformInfo = resolvePlatform();
  if (!release.files?.[platformInfo.key]) {
    // Allow local source checkouts or unsupported platforms to finish npm install cleanly.
    process.exit(0);
  }
  await ensureInstalled({
    release,
    log: (message) => process.stderr.write(`${message}\n`),
  });
} catch (error) {
  // Never fail npm install if offline or behind a proxy; bin/zuse.mjs retries on first run.
  process.stderr.write(
    `zusehq: skipping download during install (${formatError(error)}). Will download on first run.\n`,
  );
}
