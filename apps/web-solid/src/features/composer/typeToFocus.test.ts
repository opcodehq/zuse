import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { shouldCaptureKey, shouldCapturePaste, type CaptureContext } from "./typeToFocus";

const ctx = (patch: Partial<CaptureContext> = {}): CaptureContext => ({ composerReady: true, blocked: false, selecting: false, ...patch });
const key = (k: string, patch: Partial<KeyboardEvent> = {}) =>
  ({ key: k, ctrlKey: false, metaKey: false, altKey: false, isComposing: false, defaultPrevented: false, ...patch }) as KeyboardEvent;
/** A stand-in for an element inside `selector`: closest() matches when the selector list names it. */
const inside = (selector: string) => ({ closest: (list: string) => (list.split(",").map((s) => s.trim()).includes(selector) ? {} : null) }) as unknown as Element;
const plain = inside("none");

describe("shouldCaptureKey", () => {
  test("letters, digits, punctuation and / move focus from the page", () => {
    for (const k of ["a", "Z", "7", "/", "?", "@", "é"]) assert.equal(shouldCaptureKey(key(k), plain, ctx()), true, k);
  });

  test("a body target counts as the page", () => {
    assert.equal(shouldCaptureKey(key("a"), null, ctx()), true);
  });

  test("keys that are not one character are ignored", () => {
    for (const k of ["Enter", "Escape", "Tab", "ArrowUp", "F5", "Process", "Dead", "Shift"]) assert.equal(shouldCaptureKey(key(k), plain, ctx()), false, k);
  });

  test("Space is ignored because it scrolls and presses buttons", () => {
    assert.equal(shouldCaptureKey(key(" "), plain, ctx()), false);
  });

  test("a shortcut chord is ignored, Shift alone is not", () => {
    assert.equal(shouldCaptureKey(key("c", { ctrlKey: true }), plain, ctx()), false);
    assert.equal(shouldCaptureKey(key("k", { metaKey: true }), plain, ctx()), false);
    assert.equal(shouldCaptureKey(key("x", { altKey: true }), plain, ctx()), false);
    assert.equal(shouldCaptureKey(key("A", { shiftKey: true } as Partial<KeyboardEvent>), plain, ctx()), true);
  });

  test("a key another handler took or an IME composition is ignored", () => {
    assert.equal(shouldCaptureKey(key("a", { defaultPrevented: true }), plain, ctx()), false);
    assert.equal(shouldCaptureKey(key("a", { isComposing: true }), plain, ctx()), false);
  });

  test("widgets that own their keys are left alone", () => {
    for (const s of ["input", "textarea", "button", "a[href]", ".xterm", ".cm-editor", '[role="menu"]', '[role="option"]', '[role="dialog"]'])
      assert.equal(shouldCaptureKey(key("a"), inside(s), ctx()), false, s);
  });

  test("nothing happens without a ready box, with a layer open, or over a text selection", () => {
    assert.equal(shouldCaptureKey(key("a"), plain, ctx({ composerReady: false })), false);
    assert.equal(shouldCaptureKey(key("a"), plain, ctx({ blocked: true })), false);
    assert.equal(shouldCaptureKey(key("a"), plain, ctx({ selecting: true })), false);
  });
});

describe("shouldCapturePaste", () => {
  test("a paste from the page goes to the box", () => {
    assert.equal(shouldCapturePaste(plain, ctx()), true);
  });

  test("a paste into a field, or with no box or a layer open, stays where it is", () => {
    assert.equal(shouldCapturePaste(inside("input"), ctx()), false);
    assert.equal(shouldCapturePaste(plain, ctx({ composerReady: false })), false);
    assert.equal(shouldCapturePaste(plain, ctx({ blocked: true })), false);
  });

  test("a text selection does not stop a paste", () => {
    assert.equal(shouldCapturePaste(plain, ctx({ selecting: true })), true);
  });
});
