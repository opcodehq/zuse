// Type anywhere: a printable key (or a paste) pressed with focus outside any field moves to the prompt box.
// The key press is not cancelled, so the browser types it into the box once the box has focus.

/** Elements that keep their own keys: fields, widgets with typeahead, and anything that acts on a key press. */
const OWNS_KEYS = [
  "input", "textarea", "select", "button", "summary", "a[href]", ".cm-editor", ".xterm",
  "[contenteditable]:not([contenteditable=false])",
  '[role="menu"]', '[role="menuitem"]', '[role="listbox"]', '[role="option"]', '[role="combobox"]',
  '[role="tree"]', '[role="treeitem"]', '[role="tab"]', '[role="slider"]', '[role="separator"]',
  '[role="radio"]', '[role="checkbox"]', '[role="switch"]', '[role="dialog"]',
].join(",");

/** A layer that takes the keyboard while it is open. */
const LAYER = '[role="dialog"]:not(.st-page), [role="menu"], [aria-modal="true"]';

export interface CaptureContext {
  /** A visible, enabled prompt box exists on the page. */
  composerReady: boolean;
  /** A dialog, menu or palette is open. */
  blocked: boolean;
  /** Text elsewhere on the page is selected, so the user may be about to copy it. */
  selecting: boolean;
}

type KeyFacts = Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey" | "isComposing" | "defaultPrevented">;

const ownsKeys = (target: Element | null) => !!target?.closest(OWNS_KEYS);

/** Whether a key press outside the prompt box should move focus into it. */
export function shouldCaptureKey(event: KeyFacts, target: Element | null, ctx: CaptureContext): boolean {
  if (!ctx.composerReady || ctx.blocked || ctx.selecting) return false;
  if (event.defaultPrevented || event.isComposing) return false;
  if (event.ctrlKey || event.metaKey || event.altKey) return false;
  // One character: not an arrow, Tab, Enter, Escape, function key, dead key or IME key. Space scrolls and presses buttons.
  if (Array.from(event.key).length !== 1 || event.key === " ") return false;
  return !ownsKeys(target);
}

/** Whether a paste outside the prompt box should go to it. */
export function shouldCapturePaste(target: Element | null, ctx: Pick<CaptureContext, "composerReady" | "blocked">): boolean {
  return ctx.composerReady && !ctx.blocked && !ownsKeys(target);
}

const box = () => document.querySelector<HTMLTextAreaElement>(".cmp-input");

function context(): CaptureContext {
  const textarea = box();
  const selection = window.getSelection();
  return {
    composerReady: !!textarea && !textarea.disabled && textarea.getClientRects().length > 0,
    blocked: !!document.querySelector(LAYER),
    selecting: !!selection && !selection.isCollapsed,
  };
}

/** Listen on the document. `stage` takes files pasted outside the box; the return value removes the listeners. */
export function installTypeToFocus(stage: (files: File[]) => void): () => void {
  const onKey = (event: KeyboardEvent) => {
    if (!shouldCaptureKey(event, event.target as Element | null, context())) return;
    box()?.focus();
  };
  const onPaste = (event: ClipboardEvent) => {
    const textarea = box();
    if (!textarea || !shouldCapturePaste(event.target as Element | null, context())) return;
    const files = Array.from(event.clipboardData?.files ?? []);
    const text = event.clipboardData?.getData("text/plain") ?? "";
    if (!files.length && !text) return;
    // The browser pastes into the element that had focus when the event began, so move the paste by hand.
    event.preventDefault();
    textarea.focus();
    if (files.length) stage(files);
    if (text) {
      textarea.setRangeText(text, textarea.selectionStart, textarea.selectionEnd, "end");
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
    }
  };
  document.addEventListener("keydown", onKey);
  document.addEventListener("paste", onPaste);
  return () => {
    document.removeEventListener("keydown", onKey);
    document.removeEventListener("paste", onPaste);
  };
}
