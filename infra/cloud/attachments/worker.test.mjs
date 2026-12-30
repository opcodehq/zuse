import {test} from 'node:test';
import assert from 'node:assert/strict';
import {createDecipheriv, createHash, randomBytes} from 'node:crypto';
import {copy, seal} from './worker.mjs';

const TOKEN = 'control-token-0000000000000000000000000';
const PART = 512 * 1024;
const file = randomBytes(PART + 1234);
const key = randomBytes(32);
const parts = [0, 1].map(seq => ({seq, url: `https://account.r2.cloudflarestorage.com/bucket/part/${seq}?signed`}));
const job = (changes = {}) => ({
  source: {url: 'https://files.slack.com/files-pri/T1-F1/download/clip.mov', token: 'xoxb-secret'},
  sizeBytes: file.length,
  asset: {id: 'asset_1', key: key.toString('base64url'), parts},
  ...changes,
});
function world({source = () => new Response(file), stored = () => 200} = {}) {
  const puts = [], reads = [];
  return {puts, reads, fetcher: async (url, options) => {
    if (options.method === 'PUT') {
      assert.equal(options.headers['if-none-match'], '*');
      assert.equal(options.headers.authorization, undefined);
      puts.push({url, body: Buffer.from(options.body)});
      return new Response(null, {status: stored(url)});
    }
    reads.push({url, options});
    return source();
  }};
}
const send = (body, w, token = TOKEN) => copy(new Request('https://attachments.example/copy', {method: 'POST', headers: {authorization: `Bearer ${token}`}, body: JSON.stringify(body)}), {CONTROL_TOKEN: TOKEN}, w.fetcher);

test('a file reaches storage sealed as the apps seal it', async () => {
  const w = world();
  const response = await send(job(), w);
  assert.equal(response.status, 200);
  assert.deepEqual(await response.json(), {sha256: createHash('sha256').update(file).digest('base64url'), sizeBytes: file.length});
  assert.equal(w.reads[0].options.headers.authorization, 'Bearer xoxb-secret');
  assert.equal(w.puts.length, 2);
  const plain = w.puts.sort((a, b) => a.url < b.url ? -1 : 1).map(({body}, seq) => {
    const nonce = Buffer.concat([Buffer.from('zap1'), Buffer.from([0, 0, 0, 0, 0, 0, 0, seq])]);
    const open = createDecipheriv('aes-256-gcm', key, nonce);
    open.setAAD(Buffer.from(`zuse-asset-part-v1\nasset_1\n${seq}\n${file.length}`));
    open.setAuthTag(body.subarray(-16));
    return Buffer.concat([open.update(body.subarray(0, -16)), open.final()]);
  });
  assert.ok(Buffer.concat(plain).equals(file));
});
// The same vector is opened by `cipher` in crates/cloud/src/slack/attachments.rs.
test('sealing matches the computers', async () => {
  const key = await crypto.subtle.importKey('raw', new Uint8Array(32).fill(9), 'AES-GCM', false, ['encrypt']);
  const sealed = await seal(key, 'asset_a', 1, 600000, new TextEncoder().encode('hello'));
  const open = createDecipheriv('aes-256-gcm', Buffer.alloc(32, 9), Buffer.from('7a61703100000000000000' + '01', 'hex'));
  open.setAAD(Buffer.from('zuse-asset-part-v1\nasset_a\n1\n600000'));
  open.setAuthTag(Buffer.from(sealed.subarray(-16)));
  assert.equal(open.update(Buffer.from(sealed.subarray(0, -16))).toString() + open.final().toString(), 'hello');
  // The server's own test asserts these same bytes (crates/cloud/src/slack/tests/attachments.rs).
  assert.equal(Buffer.from(sealed).toString('hex'), '10ec950024c4aa49a15f74b681cd8131650c38a617');
});
test('without an asset only the digest comes back', async () => {
  const w = world();
  const response = await send(job({asset: undefined}), w);
  assert.equal((await response.json()).sha256, createHash('sha256').update(file).digest('base64url'));
  assert.equal(w.puts.length, 0);
});
test('a second try keeps the parts the first one stored', async () => {
  const w = world({stored: url => url.includes('/0?') ? 412 : 200});
  assert.equal((await send(job(), w)).status, 200);
});
test('only the API may ask, and only for these places', async () => {
  const w = world();
  assert.equal((await send(job(), w, 'wrong')).status, 401);
  for (const bad of [
    job({source: {url: 'https://evil.example/files', token: 'xoxb-secret'}}),
    job({source: {url: 'http://files.slack.com/a', token: 'xoxb-secret'}}),
    job({source: {url: 'https://files.slack.com.evil.example/a', token: 'xoxb-secret'}}),
    job({sizeBytes: 21 * 1024 * 1024}),
    job({asset: {id: 'asset_1', key: key.toString('base64url'), parts: [parts[0], {seq: 1, url: 'https://evil.example/put'}]}}),
    job({asset: {id: 'asset_1', key: key.toString('base64url'), parts: [parts[0]]}}),
  ]) assert.equal((await send(bad, w)).status, 400);
  assert.equal(w.reads.length + w.puts.length, 0);
});
test('a file the app may not read, or of another size, is never stored', async () => {
  for (const source of [
    () => new Response(null, {status: 302, headers: {location: 'https://example.slack.com/signin'}}),
    () => new Response('<html>sign in</html>'),
    () => new Response(Buffer.concat([file, Buffer.from('x')])),
  ]) {
    const w = world({source});
    assert.equal((await send(job(), w)).status, 502);
    assert.equal(w.puts.length, 0);
  }
});
test('storage that refuses a part is said', async () => {
  assert.equal((await send(job(), world({stored: () => 500}))).status, 503);
});
