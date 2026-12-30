import { createReadStream, createWriteStream } from 'node:fs';
import { chmod, mkdir, open, symlink } from 'node:fs/promises';
import path from 'node:path';
import { pipeline } from 'node:stream/promises';
import { createGunzip, createInflateRaw } from 'node:zlib';

const WINDOWS_RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\.|$)/i;

/**
 * Validate a POSIX archive entry path and return normalized segments.
 * Mirrors the safety rules in scripts/install.sh and scripts/distribution.py.
 */
export function validateArchivePath(rawName, expectedRoot, seen) {
  if (typeof rawName !== 'string' || rawName.length === 0) {
    throw new Error(`Invalid archive path: ${rawName}`);
  }
  if (rawName.includes('\0') || rawName.includes('\\') || rawName.includes(':')) {
    throw new Error(`Unsafe archive path: ${rawName}`);
  }
  if (rawName.startsWith('/')) {
    throw new Error(`Absolute archive path is not allowed: ${rawName}`);
  }
  const trimmed = rawName.replace(/\/+$/, '');
  if (trimmed.length === 0) {
    throw new Error(`Unsafe archive path: ${rawName}`);
  }
  const parts = trimmed.split('/');
  for (const part of parts) {
    if (part === '' || part === '.' || part === '..' || WINDOWS_RESERVED.test(part)) {
      throw new Error(`Unsafe archive path: ${rawName}`);
    }
  }
  if (parts[0] !== expectedRoot) {
    throw new Error(`Unexpected archive root in path: ${rawName}`);
  }
  const normalized = parts.join('/');
  if (seen.has(normalized)) {
    throw new Error(`Duplicate archive path: ${rawName}`);
  }
  seen.add(normalized);
  return { normalized, parts };
}

function readTarString(buf, offset, length) {
  let end = offset;
  const max = offset + length;
  while (end < max && buf[end] !== 0) end += 1;
  return buf.toString('utf8', offset, end);
}

function readTarNumber(buf, offset, length) {
  // GNU/PAX base-256 encoding when the high bit is set.
  if ((buf[offset] & 0x80) !== 0) {
    let value = 0;
    for (let i = 1; i < length; i += 1) {
      value = value * 256 + buf[offset + i];
    }
    return value;
  }
  const text = readTarString(buf, offset, length).trim();
  if (!text) return 0;
  const value = Number.parseInt(text, 8);
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error(`Invalid tar numeric field: ${text}`);
  }
  return value;
}

function parsePaxRecords(buffer) {
  const records = {};
  let offset = 0;
  while (offset < buffer.length) {
    const space = buffer.indexOf(0x20, offset);
    if (space === -1) break;
    const length = Number.parseInt(buffer.toString('ascii', offset, space), 10);
    if (!Number.isSafeInteger(length) || length <= 0 || offset + length > buffer.length) {
      throw new Error('Malformed PAX header in tar archive');
    }
    const line = buffer.toString('utf8', space + 1, offset + length - 1);
    const eq = line.indexOf('=');
    if (eq !== -1) {
      records[line.slice(0, eq)] = line.slice(eq + 1);
    }
    offset += length;
  }
  return records;
}

function isZeroBlock(buf) {
  for (let i = 0; i < buf.length; i += 1) {
    if (buf[i] !== 0) return false;
  }
  return true;
}

function verifyTarChecksum(header) {
  const expected = readTarNumber(header, 148, 8);
  let unsignedSum = 0;
  let signedSum = 0;
  for (let i = 0; i < 512; i += 1) {
    const byte = i >= 148 && i < 156 ? 0x20 : header[i];
    unsignedSum += byte;
    signedSum += byte < 128 ? byte : byte - 256;
  }
  if (expected !== unsignedSum && expected !== signedSum) {
    throw new Error('Invalid tar header checksum');
  }
}

async function writeChunk(stream, chunk) {
  if (!stream.write(chunk)) {
    await new Promise((resolve, reject) => {
      const onDrain = () => {
        stream.off('error', onError);
        resolve();
      };
      const onError = (error) => {
        stream.off('drain', onDrain);
        reject(error);
      };
      stream.once('drain', onDrain);
      stream.once('error', onError);
    });
  }
}

async function closeStream(stream) {
  await new Promise((resolve, reject) => {
    const onFinish = () => {
      stream.off('error', onError);
      resolve();
    };
    const onError = (error) => {
      stream.off('finish', onFinish);
      reject(error);
    };
    stream.once('finish', onFinish);
    stream.once('error', onError);
    stream.end();
  });
}

/**
 * Stream-extract a .tar.gz archive with strict path and entry-type checks.
 * Uses bounded memory regardless of archive size.
 */
export async function extractTarGz(archivePath, destinationDir, expectedRoot) {
  const gunzip = createGunzip();
  const source = createReadStream(archivePath);
  source.on('error', (error) => gunzip.destroy(error));
  const stream = source.pipe(gunzip);

  // Pull exact byte slices from the gunzipped stream without buffering the whole archive.
  const iterator = stream[Symbol.asyncIterator]();
  let pending = Buffer.alloc(0);
  let eof = false;

  async function pullChunk() {
    if (eof) return false;
    const { value, done } = await iterator.next();
    if (done) {
      eof = true;
      return false;
    }
    pending = pending.length === 0 ? value : Buffer.concat([pending, value]);
    return true;
  }

  async function readExact(count) {
    while (pending.length < count) {
      if (!(await pullChunk())) return null;
    }
    const out = pending.subarray(0, count);
    pending = pending.subarray(count);
    return out;
  }

  async function skipBytes(count) {
    let remaining = count;
    while (remaining > 0) {
      if (pending.length === 0 && !(await pullChunk())) {
        throw new Error('Unexpected end of tar archive');
      }
      const take = Math.min(remaining, pending.length);
      pending = pending.subarray(take);
      remaining -= take;
    }
  }

  async function copyToFile(filePath, size, mode) {
    await mkdir(path.dirname(filePath), { recursive: true });
    const out = createWriteStream(filePath, { mode });
    let remaining = size;
    try {
      while (remaining > 0) {
        if (pending.length === 0 && !(await pullChunk())) {
          throw new Error('Unexpected end of tar entry');
        }
        const take = Math.min(remaining, pending.length);
        const chunk = pending.subarray(0, take);
        pending = pending.subarray(take);
        remaining -= take;
        await writeChunk(out, chunk);
      }
      await closeStream(out);
    } catch (error) {
      out.destroy();
      throw error;
    }
    if (process.platform !== 'win32') {
      await chmod(filePath, mode);
    }
  }

  const seen = new Set();
  const allowedSymlink = `${expectedRoot}/bin/zuse-server`;
  let globalPax = {};
  let nextPax = null;
  let nextLongName = null;
  let nextLongLink = null;
  let zeroBlocks = 0;

  try {
    while (true) {
      const header = await readExact(512);
      if (!header) break;
      if (isZeroBlock(header)) {
        zeroBlocks += 1;
        if (zeroBlocks >= 2) break;
        continue;
      }
      zeroBlocks = 0;
      verifyTarChecksum(header);

      const typeflag = String.fromCharCode(header[156]);
      let size = readTarNumber(header, 124, 12);
      const padding = (512 - (size % 512)) % 512;

      if (typeflag === 'x' || typeflag === 'g') {
        const data = await readExact(size);
        if (!data) throw new Error('Unexpected end of PAX header');
        await skipBytes(padding);
        const parsed = parsePaxRecords(data);
        if (typeflag === 'g') {
          globalPax = { ...globalPax, ...parsed };
        } else {
          nextPax = { ...(nextPax ?? {}), ...parsed };
        }
        continue;
      }

      if (typeflag === 'L' || typeflag === 'K') {
        const data = await readExact(size);
        if (!data) throw new Error('Unexpected end of GNU long name entry');
        await skipBytes(padding);
        const text = data.toString('utf8').replace(/\0+$/, '');
        if (typeflag === 'L') nextLongName = text;
        else nextLongLink = text;
        continue;
      }

      const pax = { ...globalPax, ...(nextPax ?? {}) };
      nextPax = null;

      let name = readTarString(header, 0, 100);
      const prefix = readTarString(header, 345, 155);
      if (prefix) name = `${prefix}/${name}`;
      if (nextLongName !== null) {
        name = nextLongName;
        nextLongName = null;
      }
      if (pax.path) name = pax.path;

      let linkname = readTarString(header, 157, 100);
      if (nextLongLink !== null) {
        linkname = nextLongLink;
        nextLongLink = null;
      }
      if (pax.linkpath) linkname = pax.linkpath;

      if (pax.size !== undefined) {
        const paxSize = Number.parseInt(pax.size, 10);
        if (!Number.isSafeInteger(paxSize) || paxSize < 0) {
          throw new Error(`Invalid PAX size: ${pax.size}`);
        }
        size = paxSize;
      }

      const mode = readTarNumber(header, 100, 8) & 0o777;
      const { normalized, parts } = validateArchivePath(name, expectedRoot, seen);
      const targetPath = path.join(destinationDir, ...parts);

      if (typeflag === '5') {
        if (size !== 0) {
          await skipBytes(size + padding);
        }
        await mkdir(targetPath, { recursive: true });
      } else if (typeflag === '0' || typeflag === '\0') {
        await copyToFile(targetPath, size, mode || 0o644);
        if (padding > 0) await skipBytes(padding);
      } else if (typeflag === '2') {
        if (normalized !== allowedSymlink || linkname !== 'zuse') {
          throw new Error(`Unexpected symlink in archive: ${normalized} -> ${linkname}`);
        }
        if (size !== 0) {
          await skipBytes(size + padding);
        }
        await mkdir(path.dirname(targetPath), { recursive: true });
        await symlink(linkname, targetPath);
      } else {
        throw new Error(`Unsupported tar entry type '${typeflag}' for ${normalized}`);
      }
    }
  } finally {
    source.destroy();
    gunzip.destroy();
  }
}

const ZIP_EOCD_SIG = 0x06054b50;
const ZIP64_EOCD_LOCATOR_SIG = 0x07064b50;
const ZIP64_EOCD_SIG = 0x06064b50;
const ZIP_CD_SIG = 0x02014b50;
const ZIP_LFH_SIG = 0x04034b50;

/**
 * Extract a .zip archive with strict path, symlink, and compression checks.
 * Reads the Central Directory first so unsafe entries are rejected before writing anything.
 */
export async function extractZip(archivePath, destinationDir, expectedRoot) {
  const handle = await open(archivePath, 'r');
  try {
    const stat = await handle.stat();
    const fileSize = stat.size;
    if (fileSize < 22) {
      throw new Error('Zip archive is too small');
    }

    const tailSize = Math.min(fileSize, 65557);
    const tail = Buffer.allocUnsafe(tailSize);
    await handle.read(tail, 0, tailSize, fileSize - tailSize);

    let eocdOffset = -1;
    for (let i = tailSize - 22; i >= 0; i -= 1) {
      if (tail.readUInt32LE(i) === ZIP_EOCD_SIG) {
        const commentLen = tail.readUInt16LE(i + 20);
        if (i + 22 + commentLen === tailSize) {
          eocdOffset = i;
          break;
        }
      }
    }
    if (eocdOffset === -1) {
      throw new Error('Could not find zip end-of-central-directory record');
    }

    let entryCount = tail.readUInt16LE(eocdOffset + 10);
    let cdSize = tail.readUInt32LE(eocdOffset + 12);
    let cdOffset = tail.readUInt32LE(eocdOffset + 16);

    if (entryCount === 0xffff || cdSize === 0xffffffff || cdOffset === 0xffffffff) {
      const locatorOffset = eocdOffset - 20;
      if (locatorOffset < 0 || tail.readUInt32LE(locatorOffset) !== ZIP64_EOCD_LOCATOR_SIG) {
        throw new Error('Missing ZIP64 end-of-central-directory locator');
      }
      const zip64Offset = Number(tail.readBigUInt64LE(locatorOffset + 8));
      const zip64 = Buffer.allocUnsafe(56);
      await handle.read(zip64, 0, 56, zip64Offset);
      if (zip64.readUInt32LE(0) !== ZIP64_EOCD_SIG) {
        throw new Error('Invalid ZIP64 end-of-central-directory record');
      }
      entryCount = Number(zip64.readBigUInt64LE(32));
      cdSize = Number(zip64.readBigUInt64LE(40));
      cdOffset = Number(zip64.readBigUInt64LE(48));
    }

    const cd = Buffer.allocUnsafe(cdSize);
    await handle.read(cd, 0, cdSize, cdOffset);

    const seen = new Set();
    const entries = [];
    let pos = 0;

    for (let index = 0; index < entryCount; index += 1) {
      if (pos + 46 > cd.length || cd.readUInt32LE(pos) !== ZIP_CD_SIG) {
        throw new Error('Invalid zip central directory entry');
      }
      const flags = cd.readUInt16LE(pos + 8);
      const method = cd.readUInt16LE(pos + 10);
      let compressedSize = cd.readUInt32LE(pos + 20);
      let uncompressedSize = cd.readUInt32LE(pos + 24);
      const nameLen = cd.readUInt16LE(pos + 28);
      const extraLen = cd.readUInt16LE(pos + 30);
      const commentLen = cd.readUInt16LE(pos + 32);
      const externalAttr = cd.readUInt32LE(pos + 38);
      let localHeaderOffset = cd.readUInt32LE(pos + 42);

      const rawName = cd.toString('utf8', pos + 46, pos + 46 + nameLen);
      const extra = cd.subarray(pos + 46 + nameLen, pos + 46 + nameLen + extraLen);
      pos += 46 + nameLen + extraLen + commentLen;

      if (flags & 0x1) {
        throw new Error(`Encrypted zip entry is not supported: ${rawName}`);
      }
      if (((externalAttr >>> 16) & 0o170000) === 0o120000) {
        throw new Error(`Zip symlinks are not allowed: ${rawName}`);
      }
      if (method !== 0 && method !== 8) {
        throw new Error(`Unsupported zip compression method ${method} for ${rawName}`);
      }

      if (
        uncompressedSize === 0xffffffff ||
        compressedSize === 0xffffffff ||
        localHeaderOffset === 0xffffffff
      ) {
        let extraPos = 0;
        while (extraPos + 4 <= extra.length) {
          const headerId = extra.readUInt16LE(extraPos);
          const dataSize = extra.readUInt16LE(extraPos + 2);
          if (headerId === 0x0001) {
            let fieldPos = extraPos + 4;
            if (uncompressedSize === 0xffffffff) {
              uncompressedSize = Number(extra.readBigUInt64LE(fieldPos));
              fieldPos += 8;
            }
            if (compressedSize === 0xffffffff) {
              compressedSize = Number(extra.readBigUInt64LE(fieldPos));
              fieldPos += 8;
            }
            if (localHeaderOffset === 0xffffffff) {
              localHeaderOffset = Number(extra.readBigUInt64LE(fieldPos));
            }
            break;
          }
          extraPos += 4 + dataSize;
        }
      }

      const isDir = rawName.endsWith('/');
      const { parts } = validateArchivePath(rawName, expectedRoot, seen);
      entries.push({
        parts,
        isDir,
        method,
        compressedSize,
        uncompressedSize,
        localHeaderOffset,
      });
    }

    const lfh = Buffer.allocUnsafe(30);
    for (const entry of entries) {
      const targetPath = path.join(destinationDir, ...entry.parts);
      if (entry.isDir) {
        await mkdir(targetPath, { recursive: true });
        continue;
      }
      await handle.read(lfh, 0, 30, entry.localHeaderOffset);
      if (lfh.readUInt32LE(0) !== ZIP_LFH_SIG) {
        throw new Error(`Invalid zip local file header for ${entry.parts.join('/')}`);
      }
      const lfhNameLen = lfh.readUInt16LE(26);
      const lfhExtraLen = lfh.readUInt16LE(28);
      const dataStart = entry.localHeaderOffset + 30 + lfhNameLen + lfhExtraLen;
      await mkdir(path.dirname(targetPath), { recursive: true });

      if (entry.compressedSize === 0) {
        const out = createWriteStream(targetPath);
        await closeStream(out);
        continue;
      }

      const input = createReadStream(archivePath, {
        start: dataStart,
        end: dataStart + entry.compressedSize - 1,
      });
      const output = createWriteStream(targetPath);
      if (entry.method === 0) {
        await pipeline(input, output);
      } else {
        await pipeline(input, createInflateRaw(), output);
      }
    }
  } finally {
    await handle.close();
  }
}
