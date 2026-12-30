import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { promisify } from 'node:util';

const execFileAsync = promisify(execFile);
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from 'node:fs';
import { mkdtemp, readFile, readlink, rm } from 'node:fs/promises';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { extractTarGz, extractZip, validateArchivePath } from '../lib/extract.mjs';
import { ensureInstalled, MARKER_FILE, resolvePlatform } from '../lib/install.mjs';

const CLI_DIR = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

function sha256(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

function buildManifest(pkgDir, { version, system, arch, links = {} }) {
  const files = {};
  const add = (rel) => {
    files[rel] = sha256(readFileSync(path.join(pkgDir, rel)));
  };
  const binName = system === 'windows' ? 'zuse.exe' : 'zuse';
  add(`bin/${binName}`);
  add('bin/release.json');
  add('share/zuse/web/index.html');
  if (system === 'windows') {
    add('bin/zuse-server.cmd');
  }
  const manifest = { format: 1, kind: 'cli', version, platform: system, arch, files };
  if (Object.keys(links).length > 0) {
    manifest.links = links;
  }
  writeFileSync(path.join(pkgDir, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n');
}

function makeFixturePackage(root, { version, system, arch }) {
  const baseName = `zuse-cli-${version}-${system}-${arch}`;
  const pkgDir = path.join(root, baseName);
  mkdirSync(path.join(pkgDir, 'bin'), { recursive: true });
  mkdirSync(path.join(pkgDir, 'share', 'zuse', 'web'), { recursive: true });
  if (system === 'windows') {
    writeFileSync(path.join(pkgDir, 'bin', 'zuse.exe'), `fake-windows-binary-${version}\n`);
    writeFileSync(path.join(pkgDir, 'bin', 'zuse-server.cmd'), '@"%~dp0zuse.exe" --as-zuse-server %*\r\n');
    writeFileSync(path.join(pkgDir, 'bin', 'release.json'), JSON.stringify({ version }) + '\n');
    writeFileSync(path.join(pkgDir, 'share', 'zuse', 'web', 'index.html'), '<!doctype html><title>Zuse</title>\n');
    buildManifest(pkgDir, { version, system, arch });
  } else {
    const binPath = path.join(pkgDir, 'bin', 'zuse');
    writeFileSync(
      binPath,
      `#!/bin/sh\nif [ "$1" = "--version" ]; then echo "zuse ${version}"; exit 0; fi\necho "args:$*"\n`,
      { mode: 0o755 },
    );
    symlinkSync('zuse', path.join(pkgDir, 'bin', 'zuse-server'));
    writeFileSync(path.join(pkgDir, 'bin', 'release.json'), JSON.stringify({ version }) + '\n');
    writeFileSync(path.join(pkgDir, 'share', 'zuse', 'web', 'index.html'), '<!doctype html><title>Zuse</title>\n');
    buildManifest(pkgDir, { version, system, arch, links: { 'bin/zuse-server': 'zuse' } });
  }
  return { baseName, pkgDir };
}

function packTarGz(parentDir, baseName, archivePath) {
  execFileSync(
    'python3',
    [
      '-c',
      'import sys, tarfile; ' +
        't = tarfile.open(sys.argv[1], "w:gz"); ' +
        't.add(sys.argv[2], arcname=sys.argv[3]); ' +
        't.close()',
      archivePath,
      path.join(parentDir, baseName),
      baseName,
    ],
    { stdio: 'inherit' },
  );
}

function packZip(parentDir, baseName, archivePath) {
  execFileSync(
    'python3',
    [
      '-c',
      'import pathlib, sys, zipfile; ' +
        'stage = pathlib.Path(sys.argv[2]); ' +
        'z = zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED); ' +
        '[z.write(p, pathlib.Path(sys.argv[3]) / p.relative_to(stage)) for p in sorted(stage.rglob("*"))]; ' +
        'z.close()',
      archivePath,
      path.join(parentDir, baseName),
      baseName,
    ],
    { stdio: 'inherit' },
  );
}

async function startFixtureServer(filesByPath) {
  let requests = 0;
  const server = http.createServer((req, res) => {
    requests += 1;
    const file = filesByPath[req.url];
    if (!file) {
      res.writeHead(404);
      res.end('not found');
      return;
    }
    res.writeHead(200, { 'Content-Type': 'application/octet-stream' });
    res.end(readFileSync(file));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  return {
    baseUrl: `http://127.0.0.1:${port}`,
    get requests() {
      return requests;
    },
    close: () => {
      server.closeAllConnections?.();
      return new Promise((resolve) => server.close(resolve));
    },
  };
}

test('validateArchivePath rejects traversal, absolute, reserved and duplicate paths', () => {
  const seen = new Set();
  assert.deepEqual(validateArchivePath('root/bin/zuse', 'root', seen).parts, ['root', 'bin', 'zuse']);
  assert.throws(() => validateArchivePath('root/bin/zuse', 'root', seen), /Duplicate/);
  assert.throws(() => validateArchivePath('/etc/passwd', 'root', new Set()), /Absolute/);
  assert.throws(() => validateArchivePath('root/../escape', 'root', new Set()), /Unsafe/);
  assert.throws(() => validateArchivePath('other/bin/zuse', 'root', new Set()), /Unexpected archive root/);
  assert.throws(() => validateArchivePath('root/bin\\zuse', 'root', new Set()), /Unsafe/);
  assert.throws(() => validateArchivePath('root/CON.txt', 'root', new Set()), /Unsafe/);
});

test('extractTarGz and extractZip unpack valid packages and reject unsafe symlinks', async (t) => {
  const tmp = await mkdtemp(path.join(os.tmpdir(), 'zuse-npm-extract-'));
  t.after(() => rm(tmp, { recursive: true, force: true }));

  const { baseName: linuxName } = makeFixturePackage(tmp, {
    version: '0.31.0',
    system: 'linux',
    arch: 'x86_64',
  });
  const tarPath = path.join(tmp, `${linuxName}.tar.gz`);
  packTarGz(tmp, linuxName, tarPath);

  const tarDest = path.join(tmp, 'tar-out');
  await extractTarGz(tarPath, tarDest, linuxName);
  assert.equal(await readlink(path.join(tarDest, linuxName, 'bin', 'zuse-server')), 'zuse');
  assert.match(await readFile(path.join(tarDest, linuxName, 'share', 'zuse', 'web', 'index.html'), 'utf8'), /Zuse/);

  // Unexpected symlink in tar archive must be refused.
  const badTar = path.join(tmp, 'bad-symlink.tar.gz');
  execFileSync('python3', [
    '-c',
    'import sys, tarfile; ' +
      't = tarfile.open(sys.argv[1], "w:gz"); ' +
      'info = tarfile.TarInfo("zuse-cli-0.31.0-linux-x86_64/evil"); ' +
      'info.type = tarfile.SYMTYPE; info.linkname = "/etc/passwd"; ' +
      't.addfile(info); t.close()',
    badTar,
  ]);
  await assert.rejects(
    () => extractTarGz(badTar, path.join(tmp, 'bad-out'), linuxName),
    /Unexpected symlink/,
  );

  // Zip archive extraction for Windows CLI packages.
  const { baseName: winName } = makeFixturePackage(tmp, {
    version: '0.31.0',
    system: 'windows',
    arch: 'x86_64',
  });
  const zipPath = path.join(tmp, `${winName}.zip`);
  packZip(tmp, winName, zipPath);

  const zipDest = path.join(tmp, 'zip-out');
  await extractZip(zipPath, zipDest, winName);
  assert.match(await readFile(path.join(zipDest, winName, 'bin', 'zuse.exe'), 'utf8'), /fake-windows-binary/);
  assert.match(await readFile(path.join(zipDest, winName, 'share', 'zuse', 'web', 'index.html'), 'utf8'), /Zuse/);
});

test('ensureInstalled downloads, verifies, caches, and bin/zuse.mjs runs the cached CLI', async (t) => {
  const tmp = await mkdtemp(path.join(os.tmpdir(), 'zuse-npm-install-'));
  t.after(() => rm(tmp, { recursive: true, force: true }));

  const version = '0.31.0';
  const platformInfo = resolvePlatform();
  const { baseName } = makeFixturePackage(tmp, {
    version,
    system: platformInfo.system,
    arch: platformInfo.arch,
  });
  const archiveName = `${baseName}${platformInfo.extension}`;
  const archivePath = path.join(tmp, archiveName);
  if (platformInfo.extension === '.zip') {
    packZip(tmp, baseName, archivePath);
  } else {
    packTarGz(tmp, baseName, archivePath);
  }
  const digest = sha256(readFileSync(archivePath));

  const server = await startFixtureServer({
    [`/download/v${version}/${archiveName}`]: archivePath,
  });
  t.after(() => server.close());

  const cacheDir = path.join(tmp, 'cache');
  const release = {
    version,
    repository: 'opcodehq/zuse',
    files: { [platformInfo.key]: { archive: archiveName, sha256: digest } },
  };
  const env = { ...process.env, ZUSE_RELEASES_URL: server.baseUrl, ZUSE_NPM_CACHE_DIR: cacheDir };

  const binary = await ensureInstalled({ release, env });
  assert.equal(server.requests, 1);
  assert.ok(existsSync(binary));
  assert.ok(existsSync(path.join(path.dirname(path.dirname(binary)), MARKER_FILE)));

  // Second call hits cache with zero network requests.
  const binaryAgain = await ensureInstalled({ release, env });
  assert.equal(binaryAgain, binary);
  assert.equal(server.requests, 1);

  // Tampered checksum is rejected and leaves nothing cached.
  const badCache = path.join(tmp, 'bad-cache');
  await assert.rejects(
    () =>
      ensureInstalled({
        release: {
          ...release,
          files: { [platformInfo.key]: { archive: archiveName, sha256: '0'.repeat(64) } },
        },
        env: { ...env, ZUSE_NPM_CACHE_DIR: badCache },
      }),
    /checksum mismatch/,
  );
  assert.equal(existsSync(path.join(badCache, `${baseName}-${'0'.repeat(16)}`)), false);

  // End-to-end invocation through bin/zuse.mjs using a release.json copy.
  const pkgStage = path.join(tmp, 'pkg');
  mkdirSync(path.join(pkgStage, 'bin'), { recursive: true });
  mkdirSync(path.join(pkgStage, 'lib'), { recursive: true });
  for (const rel of ['bin/zuse.mjs', 'lib/install.mjs', 'lib/extract.mjs']) {
    writeFileSync(path.join(pkgStage, rel), readFileSync(path.join(CLI_DIR, rel)));
  }
  writeFileSync(path.join(pkgStage, 'release.json'), JSON.stringify(release, null, 2));

  if (process.platform !== 'win32') {
    const { stdout: out } = await execFileAsync(
      process.execPath,
      [path.join(pkgStage, 'bin', 'zuse.mjs'), '--version'],
      {
        encoding: 'utf8',
        env: { ...env, ZUSE_NPM_CACHE_DIR: path.join(tmp, 'bin-cache') },
      },
    );
    assert.equal(out.trim(), `zuse ${version}`);
    const { stdout: forwarded } = await execFileAsync(
      process.execPath,
      [path.join(pkgStage, 'bin', 'zuse.mjs'), 'serve', '--lan'],
      {
        encoding: 'utf8',
        env: { ...env, ZUSE_NPM_CACHE_DIR: path.join(tmp, 'bin-cache') },
      },
    );
    assert.equal(forwarded.trim(), 'args:serve --lan');
  }
});

test('ensureInstalled verifies cross-platform Windows zip archive', async (t) => {
  const tmp = await mkdtemp(path.join(os.tmpdir(), 'zuse-npm-win-'));
  t.after(() => rm(tmp, { recursive: true, force: true }));

  const version = '0.31.0';
  const { baseName } = makeFixturePackage(tmp, {
    version,
    system: 'windows',
    arch: 'x86_64',
  });
  const archiveName = `${baseName}.zip`;
  const archivePath = path.join(tmp, archiveName);
  packZip(tmp, baseName, archivePath);
  const digest = sha256(readFileSync(archivePath));

  const server = await startFixtureServer({
    [`/download/v${version}/${archiveName}`]: archivePath,
  });
  t.after(() => server.close());

  const binary = await ensureInstalled({
    platform: 'win32',
    arch: 'x64',
    cacheDir: path.join(tmp, 'win-cache'),
    release: {
      version,
      repository: 'opcodehq/zuse',
      files: { 'windows-x86_64': { archive: archiveName, sha256: digest } },
    },
    env: {
      ...process.env,
      ZUSE_RELEASES_URL: server.baseUrl,
      ZUSE_SKIP_BINARY_CHECK: '1',
    },
  });
  assert.ok(binary.endsWith(path.join('bin', 'zuse.exe')));
  assert.ok(existsSync(binary));
});
