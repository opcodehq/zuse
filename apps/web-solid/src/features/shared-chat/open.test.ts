import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { gzipSync } from "node:zlib";
import { follows, joiner, opener, parseLink, type Frame } from "./open";
import { away, note, steady } from "./situation";

// The same secret and token as crates/engine/src/shared_chats/seal.rs.
const SECRET = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";
const TOKEN = "SpP91Q_7fRhxxPUosE2A8DhdBrseAzT1Dy2vKqwgQmM";
const SHARE = "0e6b1a52-54cf-4a43-b6bd-2f5a0f3c9d11";

/** Seals like the computer does. */
async function seal(share: string, kind: number, seq: bigint, body: unknown) {
  const secret = Uint8Array.from({ length: 32 }, (_, i) => i);
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  const info = new TextEncoder().encode("zuse shared chat: content key v1");
  const key = await crypto.subtle.deriveKey({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(), info }, base, { name: "AES-GCM", length: 256 }, false, ["encrypt"]);
  const header = new Uint8Array(17);
  header[0] = kind;
  header.fill(0xab, 1, 9);
  new DataView(header.buffer).setBigUint64(9, seq);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const id = Uint8Array.from(Buffer.from(share.replaceAll("-", ""), "hex"));
  const sealed = await crypto.subtle.encrypt({ name: "AES-GCM", iv, additionalData: new Uint8Array([...id, ...header]) }, key, new Uint8Array(gzipSync(JSON.stringify(body))));
  return new Uint8Array([...header, ...iv, ...new Uint8Array(sealed)]).buffer;
}

describe("chat links", () => {
  test("only a whole link is one", () => {
    assert.deepEqual(parseLink(`/j/${SHARE}`, `#${SECRET}`), { share: SHARE, secret: SECRET });
    for (const [path, hash] of [[`/j/${SHARE}`, ""], [`/j/${SHARE}`, `#${SECRET.slice(1)}`], ["/j/other", `#${SECRET}`], [`/${SHARE}`, `#${SECRET}`]])
      assert.equal(parseLink(path!, hash!), null);
  });

  test("shows the relay a token, and opens only frames sealed for this chat and place", async () => {
    const link = await opener(SHARE, SECRET);
    assert.equal(link.token, TOKEN);
    const sealed = await seal(SHARE, 1, 4n, { reset: [], chat: { title: "One", agent: "codex" } });
    const frame = await link.open(sealed);
    assert.deepEqual(frame, { kind: "snapshot", stream: "ab".repeat(8), seq: 4n, body: { reset: [], chat: { title: "One", agent: "codex" } } });
    const moved = sealed.slice(0);
    new Uint8Array(moved)[16]! += 1;
    await assert.rejects(link.open(moved));
    const elsewhere = await opener(SHARE.replace("0e", "1e"), SECRET);
    await assert.rejects(elsewhere.open(sealed));
  });

  test("a frame is whole once its last piece is in", () => {
    const join = joiner();
    assert.equal(join(new Uint8Array([1, 5, 6]).buffer), null);
    assert.deepEqual(new Uint8Array(join(new Uint8Array([0, 7]).buffer)!), new Uint8Array([5, 6, 7]));
    assert.deepEqual(new Uint8Array(join(new Uint8Array([0, 8]).buffer)!), new Uint8Array([8]));
  });

  test("a change applies only right after the one before it", () => {
    const stream = "ab".repeat(8);
    const change: Frame = { kind: "delta", stream, seq: 5n, body: { count: 0 } };
    assert.equal(follows({ stream, seq: 4n }, change), true);
    for (const at of [null, { stream, seq: 3n }, { stream, seq: 5n }, { stream: "00", seq: 4n }]) assert.equal(follows(at, change), false);
  });

  test("the page says whether the chat is live, old or gone", () => {
    const base = { connected: true, online: true, current: true, shown: true };
    assert.deepEqual([note(base).label, note(base).live], ["Live", true]);
    assert.equal(away(base), null);
    assert.match(away({ ...base, online: false, current: false, asOf: 1 })!.subtitle, /^Last updated /);
    // Not known to be: only the connection of this page is gone.
    assert.equal(away({ ...base, connected: false, online: false, current: false }), null);
    assert.equal(note({ ...base, online: false, current: false, shown: false }).heading, "The computer running this chat is offline");
    assert.equal(note({ ...base, current: false, asOf: 1 }).label, "Catching up…");
    assert.equal(note({ ...base, connected: false }).live, false);
    assert.equal(note({ ...base, over: { type: "ended" } }).heading, "This link doesn't work");
  });

  test("a short gap goes unsaid, a longer one doesn't", async () => {
    const live = { connected: true, online: true, current: true, shown: true };
    const lost = { ...live, connected: false, online: false, current: false };
    const said: string[] = [];
    const told = steady(now => { said.push(note(now).label); }, 30);
    told.update(live);
    told.update(lost);
    told.update({ ...lost, connected: true });
    told.update(live);
    await new Promise(done => setTimeout(done, 60));
    assert.deepEqual(said, ["Live", "Live"]);
    told.update(lost);
    await new Promise(done => setTimeout(done, 60));
    assert.deepEqual(said, ["Live", "Live", "Reconnecting…"]);
    // The end of the link is said at once.
    told.update(live);
    told.update({ ...lost, over: { type: "ended" } });
    assert.equal(said.at(-1), "Not shared");
  });
});
