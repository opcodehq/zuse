// Opens what a link's secret opens. Mirrors crates/engine/src/shared_chats/seal.rs and crates/protocol/src/shared_chats.rs.
import type { SessionMessageEntry, TranscriptFrame } from "@/core/protocol";

const HEADER = 17;
const NONCE = 12;
const text = new TextEncoder();

export interface Place { stream: string; seq: bigint }
export interface About { title: string; agent: string }
export type Body = TranscriptFrame & { chat?: About; cut?: boolean; reset?: SessionMessageEntry[] };
export interface Frame extends Place { kind: "snapshot" | "delta"; body: Body }

/** The share and secret of `/j/<id>#<secret>`, or null when the address isn't one. */
export function parseLink(path: string, hash: string): { share: string; secret: string } | null {
  const share = /^\/j\/([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})\/?$/.exec(path)?.[1];
  const secret = /^#([A-Za-z0-9_-]{43})$/.exec(hash)?.[1];
  return share && secret ? { share, secret } : null;
}

function base64url(value: string): Uint8Array<ArrayBuffer> {
  const raw = atob(value.replaceAll("-", "+").replaceAll("_", "/"));
  return Uint8Array.from(raw, char => char.charCodeAt(0));
}
const encode = (bytes: ArrayBuffer) =>
  btoa(String.fromCharCode(...new Uint8Array(bytes))).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
const hex = (bytes: Uint8Array) => Array.from(bytes, byte => byte.toString(16).padStart(2, "0")).join("");
const purpose = (name: string) => ({ name: "HKDF", hash: "SHA-256", salt: new Uint8Array(), info: text.encode(name) });

export interface Opener {
  /** What the relay is shown. The secret itself never leaves this page. */
  token: string;
  /** Rejects anything not sealed for this share and this place. */
  open(frame: ArrayBuffer): Promise<Frame>;
}

export async function opener(share: string, secret: string): Promise<Opener> {
  if (typeof DecompressionStream !== "function") throw new Error("This browser can't open shared chats");
  const base = await crypto.subtle.importKey("raw", base64url(secret), "HKDF", false, ["deriveBits", "deriveKey"]);
  const token = encode(await crypto.subtle.deriveBits(purpose("zuse shared chat: view token v1"), base, 256));
  const key = await crypto.subtle.deriveKey(purpose("zuse shared chat: content key v1"), base, { name: "AES-GCM", length: 256 }, false, ["decrypt"]);
  const id = Uint8Array.from(share.replaceAll("-", "").match(/../g)!, byte => parseInt(byte, 16));
  return {
    token,
    async open(frame) {
      const header = new Uint8Array(frame, 0, HEADER);
      const kind = header[0] === 1 ? "snapshot" : header[0] === 2 ? "delta" : null;
      if (!kind) throw new Error("Unknown shared chat frame");
      const additionalData = new Uint8Array(id.length + HEADER);
      additionalData.set(id);
      additionalData.set(header, id.length);
      const packed = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: new Uint8Array(frame, HEADER, NONCE), additionalData },
        key,
        new Uint8Array(frame, HEADER + NONCE),
      );
      const plain = new Blob([packed]).stream().pipeThrough(new DecompressionStream("gzip"));
      return {
        kind,
        stream: hex(header.slice(1, 9)),
        seq: new DataView(frame).getBigUint64(9),
        body: await new Response(plain).json() as Body,
      };
    },
  };
}

/** Joins a frame's pieces: each says whether more follows. Null until the last. */
export function joiner() {
  let pieces: Uint8Array<ArrayBuffer>[] = [];
  return (message: ArrayBuffer): ArrayBuffer | null => {
    pieces.push(new Uint8Array(message, 1));
    if (new Uint8Array(message, 0, 1)[0] === 1) return null;
    const frame = new Uint8Array(pieces.reduce((size, piece) => size + piece.length, 0));
    let at = 0;
    for (const piece of pieces) { frame.set(piece, at); at += piece.length; }
    pieces = [];
    return frame.buffer;
  };
}

/** Whether `next` applies to what is on screen. A snapshot always does. */
export const follows = (at: Place | null, next: Frame) =>
  next.kind === "snapshot" || (!!at && at.stream === next.stream && next.seq === at.seq + 1n);
