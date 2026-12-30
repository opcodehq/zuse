import assert from "node:assert/strict";
import test from "node:test";
import { insert, pieces, RATE, silent, wav } from "./audio";

const tone = (seconds: number) => Float32Array.from({ length: RATE * seconds }, (_, i) => Math.sin(i / 5) * 0.4);

test("a short recording is one piece", () => {
  assert.deepEqual(pieces(tone(12)).map(piece => piece.length), [RATE * 12]);
});

test("a long recording is cut in its pause and loses nothing", () => {
  const samples = tone(45);
  samples.fill(0, RATE * 16, RATE * 16.5);
  const cut = pieces(samples);
  assert.equal(cut.length, 3);
  assert.ok(cut[0]!.length >= RATE * 16 && cut[0]!.length <= RATE * 16.5);
  assert.ok(cut.every(piece => piece.length <= RATE * 20));
  assert.deepEqual(cut.reduce((sum, piece) => sum + piece.length, 0), samples.length);
});

test("an empty room is silent and a short word is not", () => {
  const samples = new Float32Array(RATE * 5).fill(0.0005);
  assert.equal(silent(samples), true);
  samples.set(tone(1).subarray(0, RATE / 4), RATE * 3);
  assert.equal(silent(samples), false);
});

test("a recording is a mono 16 kHz PCM16 WAV", () => {
  const bytes = wav(Float32Array.from([0, 1, -2]));
  const data = new DataView(bytes.buffer);
  assert.equal(String.fromCharCode(...bytes.subarray(0, 4), ...bytes.subarray(8, 16)), "RIFFWAVEfmt ");
  assert.deepEqual([data.getUint16(22, true), data.getUint32(24, true), data.getUint16(34, true), data.getUint32(40, true)], [1, 16_000, 16, 6]);
  assert.deepEqual([44, 46, 48].map(at => data.getInt16(at, true)), [0, 32767, -32767]);
});

test("words go in at the caret and keep the draft", () => {
  assert.deepEqual(insert("", 0, "Fix the test"), { text: "Fix the test", caret: 12 });
  assert.deepEqual(insert("Please", 6, "fix it."), { text: "Please fix it.", caret: 14 });
  assert.deepEqual(insert("Open file", 5, "the"), { text: "Open the file", caret: 9 });
  assert.equal(insert('Say "hello"', 11, "next").text, 'Say "hello" next');
  assert.equal(insert('Say ""', 5, "hello").text, 'Say "hello"');
  assert.equal(insert("Приветмир", 6, "мой").text, "Привет мой мир");
  assert.equal(insert("مرحبا", 5, "بالعالم").text, "مرحبا بالعالم");
  assert.equal(insert("파일을", 3, "열어").text, "파일을 열어");
  assert.deepEqual(insert("確認", 2, "してください"), { text: "確認してください", caret: 8 });
  assert.equal(insert("สวัสดี", 6, "ครับ").text, "สวัสดีครับ");
});
