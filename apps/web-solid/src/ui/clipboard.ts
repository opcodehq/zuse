/** Copy text; plain-http origins have no async clipboard, so fall back to a selection copy. */
export async function writeClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Denied or unfocused: try the selection copy below.
  }
  const focused = document.activeElement;
  const selection = window.getSelection();
  const ranges = selection ? Array.from({ length: selection.rangeCount }, (_, i) => selection.getRangeAt(i).cloneRange()) : [];
  const inputSelection = focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement
    ? { start: focused.selectionStart, end: focused.selectionEnd, direction: focused.selectionDirection } : null;
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.append(area);
  area.select();
  let ok = false;
  try {
    ok = document.execCommand("copy");
  } catch {
    ok = false;
  }
  area.remove();
  if (focused instanceof HTMLElement) focused.focus({ preventScroll: true });
  if (selection) {
    selection.removeAllRanges();
    for (const range of ranges) selection.addRange(range);
  }
  if (inputSelection && (focused instanceof HTMLInputElement || focused instanceof HTMLTextAreaElement) && inputSelection.start !== null && inputSelection.end !== null) {
    focused.setSelectionRange(inputSelection.start, inputSelection.end, inputSelection.direction ?? undefined);
  }
  return ok;
}

/** Use the native copy event for Cmd/Ctrl+C; it does not need async clipboard permission. */
export function copyDocumentSelection(event: ClipboardEvent): void {
  if (event.defaultPrevented || !event.clipboardData) return;
  const target = event.target instanceof Element ? event.target : document.activeElement;
  // Text fields, rich editors and terminals own their selection and clipboard formats.
  if (target?.closest("input, textarea, [contenteditable=true], .cm-editor, .xterm")) return;
  const selection = window.getSelection();
  if (!selection || selection.isCollapsed) return;
  const text = selection.toString();
  if (!text) return;
  event.clipboardData.setData("text/plain", text);
  event.preventDefault();
}

if (typeof document !== "undefined") document.addEventListener("copy", copyDocumentSelection);
