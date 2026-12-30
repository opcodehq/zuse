// Copies one file a person attached in a chat app into our object storage, so
// its bytes never pass through the API server or its database.
//
//   API ── POST /copy (where the file is, where its parts go) ──▶ this Worker
//   chat app ── the file ──▶ this Worker ── sealed parts (PUT) ──▶ storage
//   API ◀── { sha256, sizeBytes } ── this Worker
//
// Without `asset` nothing is stored and only the digest comes back: a new
// chat declares its files before its computer exists. The parts are sealed as
// the apps seal them (crates/protocol/src/cloud_assets.rs, `cipher`), so a
// computer opens them the same way.
const MAX_BYTES = 20 * 1024 * 1024;
const PART_BYTES = 512 * 1024;
const TAG_BYTES = 16;
const PARALLEL = 5;
const MAX_REQUEST = 256 * 1024;
const encoder = new TextEncoder();

const answer = (status, body) => Response.json(body, {status, headers: {'cache-control': 'no-store'}});
const base64url = bytes => btoa(String.fromCharCode(...bytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const sha256 = async bytes => new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));

async function authorized(request, env) {
  if (typeof env.CONTROL_TOKEN !== 'string' || env.CONTROL_TOKEN.length < 32) return false;
  const [given, wanted] = await Promise.all([request.headers.get('authorization') ?? '', `Bearer ${env.CONTROL_TOKEN}`].map(v => sha256(encoder.encode(v))));
  return given.reduce((different, byte, i) => different | (byte ^ wanted[i]), 0) === 0;
}
function https(value, allowed) {
  const url = new URL(value);
  if (url.protocol !== 'https:' || url.username || url.password || url.port || !allowed(url.hostname)) throw Error('address');
  return url.href;
}
function read(body) {
  const {source, sizeBytes, asset} = body;
  if (!Number.isSafeInteger(sizeBytes) || sizeBytes < 1 || sizeBytes > MAX_BYTES) throw Error('size');
  if (typeof source?.token !== 'string' || !/^[\x21-\x7e]{1,4096}$/.test(source.token)) throw Error('token');
  // The only place a chat app's token is ever sent.
  const from = https(source.url, host => host === 'files.slack.com');
  if (asset === undefined) return {from, token: source.token, sizeBytes};
  const count = Math.ceil(sizeBytes / PART_BYTES);
  if (typeof asset.id !== 'string' || !/^[A-Za-z0-9_-]{1,200}$/.test(asset.id)) throw Error('asset');
  if (typeof asset.key !== 'string' || !/^[A-Za-z0-9_-]{43}$/.test(asset.key)) throw Error('key');
  if (!Array.isArray(asset.parts) || asset.parts.length !== count) throw Error('parts');
  const parts = asset.parts.map((part, seq) => {
    if (part.seq !== seq) throw Error('parts');
    return https(part.url, host => host.endsWith('.r2.cloudflarestorage.com'));
  });
  return {from, token: source.token, sizeBytes, asset: {id: asset.id, key: asset.key, parts}};
}
async function whole(response, size) {
  const reader = response.body?.getReader();
  if (!reader) throw Error('empty');
  const bytes = new Uint8Array(size);
  let at = 0;
  for (;;) {
    const {value, done} = await reader.read();
    if (done) break;
    if (at + value.length > size) { await reader.cancel(); throw Error('longer than declared'); }
    bytes.set(value, at);
    at += value.length;
  }
  if (at !== size) throw Error('shorter than declared');
  return bytes;
}
export async function seal(key, asset, seq, size, plain) {
  const nonce = new Uint8Array(12);
  nonce.set(encoder.encode('zap1'));
  new DataView(nonce.buffer).setBigUint64(4, BigInt(seq));
  const additionalData = encoder.encode(`zuse-asset-part-v1\n${asset}\n${seq}\n${size}`);
  return new Uint8Array(await crypto.subtle.encrypt({name: 'AES-GCM', iv: nonce, additionalData, tagLength: TAG_BYTES * 8}, key, plain));
}
async function store(asset, bytes, fetcher) {
  const raw = Uint8Array.from(atob(asset.key.replace(/-/g, '+').replace(/_/g, '/')), c => c.charCodeAt(0));
  const key = await crypto.subtle.importKey('raw', raw, 'AES-GCM', false, ['encrypt']);
  let next = 0;
  const work = async () => {
    while (next < asset.parts.length) {
      const seq = next++;
      const body = await seal(key, asset.id, seq, bytes.length, bytes.subarray(seq * PART_BYTES, (seq + 1) * PART_BYTES));
      const stored = await fetcher(asset.parts[seq], {method: 'PUT', headers: {'if-none-match': '*'}, body, redirect: 'manual', signal: AbortSignal.timeout(30000)});
      await stored.body?.cancel();
      // 412: an earlier try stored this very part.
      if (!stored.ok && stored.status !== 412) throw Error(`part ${seq} (http ${stored.status})`);
    }
  };
  await Promise.all(Array.from({length: PARALLEL}, work));
}
export async function copy(request, env, fetcher = fetch) {
  if (new URL(request.url).pathname !== '/copy' || request.method !== 'POST') return answer(404, {error: 'not_found'});
  if (!await authorized(request, env)) return answer(401, {error: 'unauthorized'});
  let job;
  try {
    const text = await request.text();
    if (text.length > MAX_REQUEST) throw Error('request');
    job = read(JSON.parse(text));
  } catch { return answer(400, {error: 'invalid'}); }
  let bytes;
  try {
    const response = await fetcher(job.from, {headers: {authorization: `Bearer ${job.token}`}, redirect: 'manual', signal: AbortSignal.timeout(30000)});
    // Slack sends someone who may not read the file to its sign-in page.
    if (response.status !== 200) { await response.body?.cancel(); throw Error(`http ${response.status}`); }
    bytes = await whole(response, job.sizeBytes);
  } catch (error) {
    // The failure's own words only: never an address, token or content.
    console.error(`attachment source failed: ${error?.message ?? error}`);
    return answer(502, {error: 'source'});
  }
  if (job.asset) {
    try { await store(job.asset, bytes, fetcher); }
    catch (error) {
      console.error(`attachment storage failed: ${error?.message ?? error}`);
      return answer(503, {error: 'storage'});
    }
  }
  return answer(200, {sha256: base64url(await sha256(bytes)), sizeBytes: bytes.length});
}
export default {fetch(request, env) { return copy(request, env); }};
