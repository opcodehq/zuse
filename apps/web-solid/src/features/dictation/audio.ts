// A recording as the engine takes it: 16 kHz mono PCM16, in pieces small enough for every connection.

export const RATE = 16_000;
/** One request carries at most this much, about 850 KB as base64. */
const PIECE = RATE * 20;
/** A cut is looked for in the last part of a piece, where the speaker is quietest. */
const SEARCH = RATE * 6;
const WINDOW = RATE / 10;
/** Quieter than this throughout is an empty room, not speech. */
const SILENCE = 0.003;

function loudness(samples: Float32Array, start: number, end: number) {
  let sum = 0;
  for (let i = start; i < end; i++) sum += samples[i]! * samples[i]!;
  return Math.sqrt(sum / Math.max(1, end - start));
}

/** Cuts a long recording in its pauses. Nothing is dropped between the pieces. */
export function pieces(samples: Float32Array): Float32Array[] {
  const out: Float32Array[] = [];
  let start = 0;
  while (samples.length - start > PIECE) {
    const last = start + PIECE;
    let cut = last;
    let quietest = Infinity;
    for (let at = last - SEARCH; at + WINDOW <= last; at += WINDOW) {
      const level = loudness(samples, at, at + WINDOW);
      if (level < quietest) {
        quietest = level;
        cut = at + WINDOW / 2;
      }
    }
    out.push(samples.subarray(start, cut));
    start = cut;
  }
  out.push(samples.subarray(start));
  return out;
}

export function silent(samples: Float32Array) {
  for (let at = 0; at < samples.length; at += WINDOW) {
    if (loudness(samples, at, Math.min(at + WINDOW, samples.length)) > SILENCE) return false;
  }
  return true;
}

/** The samples as a WAV file. */
export function wav(samples: Float32Array): Uint8Array {
  const bytes = new Uint8Array(44 + samples.length * 2);
  const data = new DataView(bytes.buffer);
  const text = (at: number, value: string) => [...value].forEach((char, i) => data.setUint8(at + i, char.charCodeAt(0)));
  text(0, "RIFF");
  data.setUint32(4, 36 + samples.length * 2, true);
  text(8, "WAVEfmt ");
  data.setUint32(16, 16, true);
  data.setUint16(20, 1, true);
  data.setUint16(22, 1, true);
  data.setUint32(24, RATE, true);
  data.setUint32(28, RATE * 2, true);
  data.setUint16(32, 2, true);
  data.setUint16(34, 16, true);
  text(36, "data");
  data.setUint32(40, samples.length * 2, true);
  samples.forEach((sample, i) => data.setInt16(44 + i * 2, Math.max(-1, Math.min(1, sample)) * 32767, true));
  return bytes;
}

/** Scripts that write no spaces between words. The desktop's rule is in crates/voice/src/spacing.rs. */
const UNSPACED = String.raw`\p{scx=Han}\p{scx=Hiragana}\p{scx=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}`;
/** A straight quote closes when something stands before it. */
const ENDS_WORD = new RegExp(String.raw`(?:(?![${UNSPACED}])[\p{L}\p{M}\p{N}.,;:!?)\]،؛؟”’»]|[^\s(\[]["'])$`, "u");
const STARTS_WORD = new RegExp(String.raw`^(?![${UNSPACED}])[\p{L}\p{N}(\[“¿¡]`, "u");

/** Puts words at the caret, with a space where two words would touch. */
export function insert(text: string, at: number, words: string): { text: string; caret: number } {
  const before = text.slice(0, at);
  const after = text.slice(at);
  const between = (one: string, next: string) => (ENDS_WORD.test(one) && STARTS_WORD.test(next) ? " " : "");
  const lead = between(before, words);
  const trail = between(words, after);
  const placed = lead + words + trail;
  return { text: before + placed + after, caret: at + placed.length };
}
