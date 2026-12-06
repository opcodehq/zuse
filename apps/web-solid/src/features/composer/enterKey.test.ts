import { describe, test } from "node:test";
import assert from "node:assert/strict";
import { enterHint, enterInput, enterSends, forgetKeys, keyKind, noteKey, notePointer, type EnterInput } from "./enterKey";

const desktop: EnterInput = { typed: "physical", pointer: "mouse", coarse: false, shrunk: false, ios: false };
const phone: EnterInput = { typed: "", pointer: "touch", coarse: true, shrunk: true, ios: false };
const input = (base: EnterInput, patch: Partial<EnterInput> = {}): EnterInput => ({ ...base, ...patch });

describe("enterSends", () => {
  test("send mode always sends and newline mode never sends", () => {
    for (const value of [desktop, phone, input(phone, { typed: "physical" })]) {
      assert.equal(enterSends("send", value), true);
      assert.equal(enterSends("newline", value), false);
    }
  });

  test("auto sends on a desktop, even after an input method reported keyCode 229", () => {
    assert.equal(enterSends("auto", desktop), true);
    assert.equal(enterSends("auto", input(desktop, { typed: "software" })), true);
    assert.equal(enterSends("auto", input(desktop, { typed: "" })), true);
  });

  test("auto inserts a newline after Gboard letters", () => {
    assert.equal(enterSends("auto", input(phone, { typed: "software" })), false);
    // Chrome can resize the layout instead of the visual viewport, so the letters alone decide.
    assert.equal(enterSends("auto", input(phone, { typed: "software", shrunk: false })), false);
  });

  test("auto sends after letters from an external keyboard on a phone", () => {
    assert.equal(enterSends("auto", input(phone, { typed: "physical" })), true);
    assert.equal(enterSends("auto", input(phone, { typed: "physical", shrunk: true })), true);
  });

  test("auto prefers a newline when nothing was typed and a touch keyboard may be open", () => {
    assert.equal(enterSends("auto", input(phone, { typed: "" })), false);
    assert.equal(enterSends("auto", input(phone, { typed: "", shrunk: false })), false);
    assert.equal(enterSends("auto", input(phone, { typed: "", pointer: "", shrunk: true })), false);
  });

  test("auto sends when nothing was typed, the keyboard is hidden and the last pointer was not a touch", () => {
    assert.equal(enterSends("auto", input(phone, { typed: "", pointer: "", shrunk: false })), true);
  });

  test("auto treats a touch laptop as a phone only after a touch", () => {
    const laptop = input(desktop, { typed: "software" });
    assert.equal(enterSends("auto", laptop), true);
    assert.equal(enterSends("auto", input(laptop, { pointer: "touch" })), false);
  });
});

describe("enterSends on iOS", () => {
  // The iOS keyboard reports its letters as physical ones, so the letters must not decide.
  const iphone = input(phone, { ios: true, typed: "physical" });

  test("auto inserts a newline while the software keyboard is open", () => {
    assert.equal(enterSends("auto", iphone), false);
    assert.equal(enterSends("auto", input(iphone, { typed: "" })), false);
  });

  test("auto sends when the software keyboard is hidden, as with a hardware keyboard", () => {
    assert.equal(enterSends("auto", input(iphone, { shrunk: false })), true);
    assert.equal(enterSends("auto", input(iphone, { shrunk: false, typed: "" })), true);
  });

  test("auto still sends from a mouse, and the fixed modes do not change", () => {
    assert.equal(enterSends("auto", input(desktop, { ios: true })), true);
    assert.equal(enterSends("send", iphone), true);
    assert.equal(enterSends("newline", input(iphone, { shrunk: false })), false);
  });
});

describe("keyKind", () => {
  test("tells input method text from physical letters", () => {
    assert.equal(keyKind({ key: "Unidentified", code: "", keyCode: 229 }), "software");
    assert.equal(keyKind({ key: "a", code: "KeyA", keyCode: 229 }), "software");
    assert.equal(keyKind({ key: "a", code: "", keyCode: 65 }), "software");
    assert.equal(keyKind({ key: "a", code: "KeyA", keyCode: 65 }), "physical");
    assert.equal(keyKind({ key: "A", code: "KeyA", keyCode: 65 }), "physical");
  });

  test("ignores keys that a soft keyboard can also send as real key events", () => {
    for (const key of [
      { key: "Enter", code: "Enter", keyCode: 13 },
      { key: "Enter", code: "", keyCode: 13 },
      { key: "Backspace", code: "Backspace", keyCode: 8 },
      { key: " ", code: "Space", keyCode: 32 },
      { key: "1", code: "Digit1", keyCode: 49 },
      { key: "Shift", code: "ShiftLeft", keyCode: 16 },
    ]) assert.equal(keyKind(key), "", key.key);
  });
});

describe("key and pointer memory", () => {
  const software = { key: "Unidentified", code: "", keyCode: 229 };
  const letter = { key: "a", code: "KeyA", keyCode: 65 };
  const typed = () => enterInput().typed;

  test("an input method event after a physical letter does not hide the external keyboard", () => {
    forgetKeys();
    noteKey(letter);
    noteKey(software);
    assert.equal(typed(), "physical");
  });

  test("a physical letter replaces input method text", () => {
    forgetKeys();
    noteKey(software);
    assert.equal(typed(), "software");
    noteKey(letter);
    assert.equal(typed(), "physical");
  });

  test("a touch or a blur starts again, a mouse does not", () => {
    forgetKeys();
    noteKey(letter);
    notePointer({ pointerType: "mouse" });
    assert.equal(typed(), "physical");
    notePointer({ pointerType: "touch" });
    assert.equal(typed(), "");
    noteKey(software);
    assert.equal(typed(), "software");
    forgetKeys();
    assert.equal(typed(), "");
  });
});

describe("enterHint", () => {
  test("follows the mode, and in auto mode only a coarse pointer", () => {
    assert.equal(enterHint("send", false), "send");
    assert.equal(enterHint("newline", false), "enter");
    assert.equal(enterHint("auto", true), "enter");
    assert.equal(enterHint("auto", false), undefined);
  });
});
