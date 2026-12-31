import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, createWriteStream, existsSync } from 'node:fs';
import {
  lstat,
  mkdir,
  mkdtemp,
  readdir,
  readFile,
  readlink,
  rename,
  rm,
  writeFile,
} from 'node:fs/promises';
import http from 'node:http';
import https from 'node:https';
import os from 'node:os';
import path from 'node:path';
import { Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { fileURLToPath } from 'node:url';

import { extractTarGz, extractZip } from './extract.mjs';

export const MARKER_FILE = '.installed-by-zuse-npm';
const SHA256_RE = /^[0-9a-f]{64}$/;

const PLATFORM_MAP = {
  'linux:x64': { system: 'linux', arch: 'x86_64', extension: '.tar.gz' },
  'linux:arm64': { system: 'linux', arch: 'aarch64', extension: '.tar.gz' },
  'darwin:arm64': { system: 'macos', arch: 'aarch64', extension: '.tar.gz' },
  'darwin:x64': { system: 'macos', arch: 'x86_64', extension: '.tar.gz' },
  'win32:x64': { system: 'windows', arch: 'x86_64', extension: '.zip' },
};

export function resolvePlatform(platform = process.platform, arch = process.arch) {
  const match = PLATFORM_MAP[`${platform}:${arch}`];
  if (!match) {
    throw new Error(
      `Unsupported platform for Zuse CLI: ${platform}/${arch}. ` +
        'Supported platforms: Linux (x64, arm64), macOS (arm64, x64), Windows (x64).',
    );
  }
  const key = `${match.system}-${match.arch}`;
  const binaryName = match.system === 'windows' ? 'zuse.exe' : 'zuse';
  return { ...match, key, binaryName };
}

export async function loadRelease(releasePath) {
  const file =
    releasePath ??
    path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'release.json');
  return JSON.parse(await readFile(file, 'utf8'));
}

export function cacheRoot(env = process.env) {
  if (env.ZUSE_NPM_CACHE_DIR) {
    return path.resolve(env.ZUSE_NPM_CACHE_DIR);
  }
  return path.join(os.homedir(), '.zuse', 'npm-cli');
}

export function packagePaths(root, version, platformInfo, sha256) {
  const baseName = `zuse-cli-${version}-${platformInfo.key}`;
  const dir = path.join(root, `${baseName}-${sha256.slice(0, 16)}`);
  const binary = path.join(dir, 'bin', platformInfo.binaryName);
  const webIndex = path.join(dir, 'share', 'zuse', 'web', 'index.html');
  const marker = path.join(dir, MARKER_FILE);
  return { baseName, dir, binary, webIndex, marker };
}

export function downloadUrl(release, archive, env = process.env) {
  if (env.ZUSE_CLI_DOWNLOAD_URL) {
    return env.ZUSE_CLI_DOWNLOAD_URL;
  }
  const base = (
    env.ZUSE_RELEASES_URL || `https://github.com/${release.repository}/releases`
  ).replace(/\/+$/, '');
  return `${base}/download/v${release.version}/${archive}`;
}

async function sha256File(filePath) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(filePath)) {
    hash.update(chunk);
  }
  return hash.digest('hex');
}

export function formatError(error) {
  if (!(error instanceof Error)) return String(error);
  if (error.cause instanceof Error && error.cause.message) {
    return `${error.message}: ${error.cause.message}`;
  }
  return error.message;
}

function openHttpStream(url, version, redirects = 0) {
  if (redirects > 10) {
    return Promise.reject(new Error(`Too many redirects downloading ${url}`));
  }
  const parsed = new URL(url);
  const client = parsed.protocol === 'https:' ? https : parsed.protocol === 'http:' ? http : null;
  if (!client) {
    return Promise.reject(new Error(`Unsupported download URL protocol: ${parsed.protocol}`));
  }
  return new Promise((resolve, reject) => {
    const request = client.get(
      parsed,
      {
        headers: { 'User-Agent': `zusehq-npm/${version}` },
        autoSelectFamily: true,
      },
      (response) => {
        const status = response.statusCode ?? 0;
        if (status >= 300 && status < 400 && response.headers.location) {
          response.resume();
          const next = new URL(response.headers.location, parsed).toString();
          resolve(openHttpStream(next, version, redirects + 1));
          return;
        }
        if (status < 200 || status >= 300) {
          response.resume();
          reject(new Error(`Failed to download ${url}: HTTP ${status}`));
          return;
        }
        resolve(response);
      },
    );
    request.setTimeout(60_000, () => {
      request.destroy(new Error(`Download timed out for ${url}`));
    });
    request.on('error', reject);
  });
}

async function downloadAndVerify(url, destination, expectedSha256, version) {
  const response = await openHttpStream(url, version);
  const hash = createHash('sha256');
  const hasher = new Transform({
    transform(chunk, _encoding, callback) {
      hash.update(chunk);
      callback(null, chunk);
    },
  });
  await pipeline(response, hasher, createWriteStream(destination));
  const actual = hash.digest('hex');
  if (actual !== expectedSha256) {
    throw new Error(
      `Downloaded archive checksum mismatch: expected ${expectedSha256}, got ${actual}`,
    );
  }
}

async function walkPackage(rootDir) {
  const files = new Map();
  const links = new Map();

  async function visit(currentDir, prefix) {
    const entries = await readdir(currentDir, { withFileTypes: true });
    for (const entry of entries) {
      const full = path.join(currentDir, entry.name);
      const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
      const info = await lstat(full);
      if (info.isSymbolicLink()) {
        links.set(relative, await readlink(full));
      } else if (info.isDirectory()) {
        await visit(full, relative);
      } else if (info.isFile()) {
        files.set(relative, full);
      } else {
        throw new Error(`Unexpected file type in package: ${relative}`);
      }
    }
  }

  await visit(rootDir, '');
  return { files, links };
}

export async function verifyPackageDir(packageDir, expectedVersion, platformInfo) {
  const manifestPath = path.join(packageDir, 'manifest.json');
  const manifest = JSON.parse(await readFile(manifestPath, 'utf8'));
  if (
    manifest.format !== 1 ||
    manifest.kind !== 'cli' ||
    manifest.version !== expectedVersion ||
    manifest.platform !== platformInfo.system ||
    manifest.arch !== platformInfo.arch
  ) {
    throw new Error('Package metadata does not match the requested release');
  }

  const expectedFiles = manifest.files ?? {};
  const expectedLinks = manifest.links ?? {};
  const { files, links } = await walkPackage(packageDir);

  const expectedNames = new Set([...Object.keys(expectedFiles), 'manifest.json']);
  if (files.size !== expectedNames.size) {
    throw new Error('Package file inventory mismatch');
  }
  for (const name of expectedNames) {
    if (!files.has(name)) {
      throw new Error(`Package is missing file: ${name}`);
    }
  }

  const expectedLinkKeys = Object.keys(expectedLinks);
  if (links.size !== expectedLinkKeys.length) {
    throw new Error('Package symlink inventory mismatch');
  }
  for (const [name, target] of Object.entries(expectedLinks)) {
    if (links.get(name) !== target) {
      throw new Error(`Unexpected package symlink: ${name}`);
    }
  }
  if (platformInfo.system !== 'windows') {
    if (expectedLinkKeys.length !== 1 || expectedLinks['bin/zuse-server'] !== 'zuse') {
      throw new Error('Unexpected package links');
    }
  } else if (expectedLinkKeys.length !== 0) {
    throw new Error('Windows package must not contain symlinks');
  }

  for (const [relative, expectedDigest] of Object.entries(expectedFiles)) {
    const actual = await sha256File(files.get(relative));
    if (actual !== expectedDigest) {
      throw new Error(`Package file checksum mismatch: ${relative}`);
    }
  }

  const binary = path.join(packageDir, 'bin', platformInfo.binaryName);
  const webIndex = path.join(packageDir, 'share', 'zuse', 'web', 'index.html');
  if (!existsSync(binary) || !existsSync(webIndex)) {
    throw new Error('Package is missing the zuse binary or bundled browser app');
  }
}

function verifyExecutable(binaryPath, expectedVersion) {
  const result = spawnSync(binaryPath, ['--version'], {
    encoding: 'utf8',
    timeout: 30_000,
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  if (result.error) {
    throw new Error(`Could not run zuse binary: ${result.error.message}`);
  }
  if (result.status !== 0 || result.stdout.trim() !== `zuse ${expectedVersion}`) {
    throw new Error(
      `Packaged binary version check failed: expected "zuse ${expectedVersion}", got "${(result.stdout || result.stderr || '').trim()}"`,
    );
  }
}

function isReady(paths) {
  return existsSync(paths.binary) && existsSync(paths.webIndex) && existsSync(paths.marker);
}

/**
 * Ensure the matching verified Zuse CLI package is cached and return its executable path.
 */
export async function ensureInstalled(options = {}) {
  const env = options.env ?? process.env;
  const platformInfo = resolvePlatform(options.platform, options.arch);
  const release = options.release ?? (await loadRelease(options.releasePath));
  const entry = release.files?.[platformInfo.key];

  if (!entry || !entry.archive || !SHA256_RE.test(entry.sha256 ?? '')) {
    throw new Error(
      `Zuse ${release.version} has no published CLI archive for ${platformInfo.key}. ` +
        `Check https://github.com/${release.repository}/releases/tag/v${release.version}`,
    );
  }

  const root = options.cacheDir ?? cacheRoot(env);
  const paths = packagePaths(root, release.version, platformInfo, entry.sha256);
  if (isReady(paths)) {
    return paths.binary;
  }

  if (options.log) {
    options.log(`Downloading Zuse ${release.version} (${platformInfo.key})...`);
  }

  await mkdir(root, { recursive: true });
  const stage = await mkdtemp(path.join(root, '.install-'));
  try {
    const archiveFile = path.join(stage, entry.archive);
    const url = downloadUrl(release, entry.archive, env);
    await downloadAndVerify(url, archiveFile, entry.sha256, release.version);

    const unpacked = path.join(stage, 'unpacked');
    await mkdir(unpacked);
    if (entry.archive.endsWith('.zip')) {
      await extractZip(archiveFile, unpacked, paths.baseName);
    } else if (entry.archive.endsWith('.tar.gz')) {
      await extractTarGz(archiveFile, unpacked, paths.baseName);
    } else {
      throw new Error(`Unsupported archive format: ${entry.archive}`);
    }

    const stagedPackage = path.join(unpacked, paths.baseName);
    await verifyPackageDir(stagedPackage, release.version, platformInfo);
    if (env.ZUSE_SKIP_BINARY_CHECK !== '1') {
      verifyExecutable(path.join(stagedPackage, 'bin', platformInfo.binaryName), release.version);
    }
    await writeFile(path.join(stagedPackage, MARKER_FILE), `${release.version}\n`);

    try {
      await rename(stagedPackage, paths.dir);
    } catch (error) {
      // Another process may have completed the exact same verified install concurrently.
      if (!isReady(paths)) {
        throw error;
      }
    }
  } finally {
    await rm(stage, { recursive: true, force: true });
  }

  return paths.binary;
}
