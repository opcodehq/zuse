// Decides whether a plain Enter in the composer sends or inserts a newline.
// A touch keyboard has no Shift+Enter, so "auto" tells it apart from a physical keyboard on every key press.
// Android Gboard reports its Enter key as a physical one (`code` "Enter"), but its letters as `Unidentified` with keyCode 229.
// The iOS keyboard reports its letters as physical ones (`code` "KeyA"), so on iOS only the visible keyboard tells the two apart.
import type { EnterKeyMode } from "../settings/prefs";

export interface EnterInput {
  /** The kind of the latest letter or symbol key in the composer. Enter is not counted. */
  typed: "software" | "physical" | "";
  /** `pointerType` of the latest pointer event on the composer, or an empty string. */
  pointer: string;
  /** Whether the primary pointer is coarse, such as a finger on a phone. */
  coarse: boolean;
  /** Whether a software keyboard covers part of the page. */
  shrunk: boolean;
  /** Whether the browser is WebKit on an iPhone or an iPad. Its software keyboard letters look like physical ones. */
  ios: boolean;
}

const touching = (pointer: string) => pointer === "touch" || pointer === "pen";

export function enterSends(mode: EnterKeyMode, input: EnterInput): boolean {
  if (mode !== "auto") return mode === "send";
  // A mouse and a keyboard. A desktop input method reports keyCode 229 too, so it must not count here.
  if (!input.coarse && !touching(input.pointer)) return true;
  // The letters say nothing here. A hardware keyboard keeps the software one hidden.
  if (input.ios) return !input.shrunk;
  if (input.typed) return input.typed === "physical";
  // Nothing typed yet, for example after dictation. A wrong newline costs less than a wrong send.
  return !(input.shrunk || touching(input.pointer));
}

/** The label Gboard and other software keyboards show on the Enter key. */
export function enterHint(mode: EnterKeyMode, coarse: boolean): "send" | "enter" | undefined {
  if (mode === "auto") return coarse ? "enter" : undefined;
  return mode === "send" ? "send" : "enter";
}

/**
 * What a key press says about the keyboard. Text from an input method is `Unidentified` or keyCode 229.
 * A soft keyboard can send Space, Backspace and Enter as real key events, so only a letter proves a physical keyboard.
 */
export const keyKind = (event: Pick<KeyboardEvent, "key" | "code" | "keyCode">): EnterInput["typed"] => {
  if (event.keyCode === 229 || event.key === "Unidentified") return "software";
  if (event.key.length !== 1) return "";
  return /^Key[A-Z]$/.test(event.code) ? "physical" : event.code === "" ? "software" : "";
};

let lastPointer = "";
let lastTyped: EnterInput["typed"] = "";

/** A touch on the composer can bring up the software keyboard, so what the keys said before it no longer counts. */
export const notePointer = (event: Pick<PointerEvent, "pointerType">) => {
  lastPointer = event.pointerType;
  if (touching(lastPointer)) lastTyped = "";
};

/** An input method also reports keyCode 229 while an external keyboard types, so a physical letter stays until the focus or a touch changes. */
export const noteKey = (event: Pick<KeyboardEvent, "key" | "code" | "keyCode">) => {
  const kind = keyKind(event);
  if (kind === "physical" || (kind && lastTyped !== "physical")) lastTyped = kind;
};

/** A new focus starts with nothing known about the keyboard. */
export const forgetKeys = () => void (lastTyped = "");

export const coarsePointer = () => typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;

// The visual viewport is shorter than the window while a software keyboard is open. iOS zooms on focus and then reports
// the window size of the zoomed page, so the gap holds for a zoom, and its size on the screen is the gap times the scale.
// Elsewhere a pinch zoom shrinks only the visual viewport, so a zoomed page is not taken for a keyboard.
const keyboardShrunk = (ios: boolean) =>
  typeof visualViewport === "object" && !!visualViewport && (ios || visualViewport.scale === 1) && (innerHeight - visualViewport.height) * visualViewport.scale > 120;

// iPadOS asks for the desktop site by default, so its user agent says Macintosh. A Mac has no touch points.
const iosBrowser = () => typeof navigator === "object" && (/iP(hone|ad|od)/.test(navigator.userAgent) || (navigator.userAgent.includes("Macintosh") && navigator.maxTouchPoints > 1));

export const enterInput = (): EnterInput => {
  const ios = iosBrowser();
  return { typed: lastTyped, pointer: lastPointer, coarse: coarsePointer(), shrunk: keyboardShrunk(ios), ios };
};
