#!/usr/bin/env node
import { spawn } from 'node:child_process';

import { ensureInstalled, formatError } from '../lib/install.mjs';

let binary;
try {
  binary = await ensureInstalled({
    log: (message) => process.stderr.write(`${message}\n`),
  });
} catch (error) {
  process.stderr.write(`zusehq: ${formatError(error)}\n`);
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: 'inherit' });

// Keep the wrapper alive until the child handles terminal interrupts cleanly.
const onSigInt = () => {};
const onSigTerm = () => child.kill('SIGTERM');
const onSigHup = () => child.kill('SIGHUP');
process.on('SIGINT', onSigInt);
process.on('SIGTERM', onSigTerm);
if (process.platform !== 'win32') {
  process.on('SIGHUP', onSigHup);
}

child.on('error', (error) => {
  process.stderr.write(`zusehq: failed to start ${binary}: ${error.message}\n`);
  process.exit(1);
});

child.on('exit', (code, signal) => {
  process.off('SIGINT', onSigInt);
  process.off('SIGTERM', onSigTerm);
  if (process.platform !== 'win32') {
    process.off('SIGHUP', onSigHup);
  }
  if (signal) {
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});
