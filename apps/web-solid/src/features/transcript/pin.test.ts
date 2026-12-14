import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { nextPinned, type ScrollStep } from "./pin";

const step = (patch: Partial<ScrollStep>): ScrollStep => ({
  distance: 0, top: 1000, prevDistance: 0, prevTop: 1000, intent: false, ...patch,
});

describe("nextPinned", () => {
  test("a short move up from the end unpins, even with no recent input", () => {
    assert.equal(nextPinned(true, step({ top: 960, distance: 40 })), false);
  });

  test("a move up stays unpinned while layout events fire", () => {
    assert.equal(nextPinned(false, step({ top: 960, prevTop: 1000, distance: 40 })), false);
  });

  test("a clamp after the content shrinks does not unpin", () => {
    assert.equal(nextPinned(true, step({ top: 900, prevTop: 1000, distance: 0 })), true);
  });

  test("a clamp does not pin a reader who is near the end", () => {
    assert.equal(nextPinned(false, step({ top: 900, prevTop: 1000, prevDistance: 30, distance: 30 })), false);
  });

  test("rounding noise in the distance does not unpin", () => {
    assert.equal(nextPinned(true, step({ top: 999.6, prevTop: 1000, prevDistance: 0.2, distance: 0.6 })), true);
  });

  test("a one pixel move up unpins", () => {
    assert.equal(nextPinned(true, step({ top: 999, prevTop: 1000, distance: 1 })), false);
  });

  test("a move down to the end pins again", () => {
    assert.equal(nextPinned(false, step({ top: 1000, prevTop: 960, prevDistance: 40, distance: 0 })), true);
  });

  test("a move down that ends close to the end pins again", () => {
    assert.equal(nextPinned(false, step({ top: 985, prevTop: 945, prevDistance: 55, distance: 15, intent: true })), true);
  });

  test("a move down that stops one key step short of the end stays unpinned", () => {
    assert.equal(nextPinned(false, step({ top: 960, prevTop: 920, prevDistance: 80, distance: 40, intent: true })), false);
  });

  test("a move down that stops short of the end stays unpinned", () => {
    assert.equal(nextPinned(false, step({ top: 700, prevTop: 600, prevDistance: 400, distance: 300, intent: true })), false);
  });

  test("a scroll away from the end with recent input unpins", () => {
    assert.equal(nextPinned(true, step({ top: 1000, prevTop: 1000, distance: 200, intent: true })), false);
  });

  test("growth far from the end with no input keeps the pin", () => {
    assert.equal(nextPinned(true, step({ top: 1000, prevTop: 1000, distance: 400 })), true);
  });

  test("the return from a bottom rubber band does not unpin", () => {
    assert.equal(nextPinned(true, step({ top: 1000, prevTop: 1020, prevDistance: -20, distance: 0 })), true);
  });

  test("a move up from the rubber band that ends away from the end unpins", () => {
    assert.equal(nextPinned(true, step({ top: 990, prevTop: 1020, prevDistance: -20, distance: 10 })), false);
  });
});
