import { Portal } from "@solidjs/web";
import { createEffect, createSignal, onSettled, onCleanup, Show } from "solid-js";
import { addDraftAnnotation } from "@/features/composer/drafts";
import { Icon } from "@/ui/Icon";
import { entryForNode } from "./selection";

interface SelectedText { quote: string; entryId: string; indices: number[] }

export function Annotations(props: { chatId: string; scroller: () => HTMLElement; onSelection: (indices: number[] | null) => void; onEditing: (editing: boolean) => void; mounted: () => readonly string[] }) {
  const [selected, setSelected] = createSignal<SelectedText | null>(null);
  const [draft, setDraft] = createSignal<SelectedText | null>(null);
  const [note, setNote] = createSignal("");
  const [position, setPosition] = createSignal({ left: 0, top: 0, below: false, visible: false });
  let popup: HTMLDivElement | undefined;
  let editor: HTMLTextAreaElement | undefined;
  let range: Range | null = null;
  let endpoints: { anchor: Node; anchorOffset: number; focus: Node; focusOffset: number } | null = null;

  const place = () => {
    if (!range || !popup || !range.startContainer.isConnected) return;
    const rect = range.getClientRects()[0] ?? range.getBoundingClientRect();
    const viewport = props.scroller().getBoundingClientRect();
    const visible = rect.bottom > viewport.top && rect.top < viewport.bottom;
    const width = popup.offsetWidth;
    const height = popup.offsetHeight;
    // The popover is portaled and fixed, so keep it inside the transcript viewport.
    // Escaping past its bottom edge would cover the composer and steal its clicks.
    const minTop = viewport.top + 8;
    const maxTop = viewport.bottom - height - 8;
    const above = rect.top - height - 8;
    const below = above < minTop && rect.bottom + 8 <= maxTop;
    const top = below ? rect.bottom + 8 : above;
    setPosition({
      left: Math.max(8, Math.min(window.innerWidth - width - 8, rect.left + rect.width / 2 - width / 2)),
      top: Math.max(minTop, Math.min(maxTop, top)),
      below,
      visible: visible && maxTop >= minTop,
    });
  };
  const clearHighlight = () => { if (typeof CSS !== "undefined" && "highlights" in CSS) CSS.highlights.delete("chat-annotation"); };
  onCleanup(clearHighlight);
  const dismiss = () => {
    clearHighlight();
    props.onEditing(false);
    setDraft(null);
    setSelected(null);
    endpoints = null;
    range = null;
    props.onSelection(null);
  };

  // Reconciliation can collapse a native range when keyed rows move. Preserve its endpoints.
  createEffect(() => props.mounted(), () => {
    const saved = endpoints;
    if (!saved) return;
    queueMicrotask(() => {
      if (!saved.anchor.isConnected || !saved.focus.isConnected || endpoints !== saved) return;
      const selection = window.getSelection();
      if (selection?.isCollapsed && !popup?.contains(document.activeElement)) {
        selection.setBaseAndExtent(saved.anchor, saved.anchorOffset, saved.focus, saved.focusOffset);
      }
      place();
    });
  });
  createEffect(() => [selected(), draft()] as const, () => queueMicrotask(place));

  onSettled(() => {
    const selectionChanged = () => {
      // Typing a note must not dismiss its quote or release the selected rows.
      if (draft()) return;
      const selection = window.getSelection();
      const start = entryForNode(selection?.anchorNode ?? null);
      const end = entryForNode(selection?.focusNode ?? null);
      const root = props.scroller();
      if (!selection || selection.isCollapsed || !start || !end || !root.contains(start) || !root.contains(end) || !selection.toString().trim()) {
        dismiss();
        return;
      }
      endpoints = { anchor: selection.anchorNode!, anchorOffset: selection.anchorOffset, focus: selection.focusNode!, focusOffset: selection.focusOffset };
      range = selection.getRangeAt(0).cloneRange();
      const value = { quote: selection.toString(), entryId: start.dataset.entry!, indices: [Number(start.dataset.index), Number(end.dataset.index)] };
      setSelected(value);
      props.onSelection(value.indices);
      queueMicrotask(place);
    };
    const outside = (event: PointerEvent) => {
      if (!popup?.contains(event.target as Node) && draft()) dismiss();
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape" && (draft() || selected())) {
        event.preventDefault();
        event.stopPropagation();
        dismiss();
        window.getSelection()?.removeAllRanges();
        props.scroller().focus({ preventScroll: true });
      }
    };
    document.addEventListener("selectionchange", selectionChanged);
    document.addEventListener("pointerdown", outside);
    document.addEventListener("keydown", key);
    window.addEventListener("resize", place);
    const root = props.scroller();
    root.addEventListener("scroll", place);
    return () => {
      document.removeEventListener("selectionchange", selectionChanged);
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("keydown", key);
      window.removeEventListener("resize", place);
      root.removeEventListener("scroll", place);
    };
  });

  const begin = () => {
    const value = selected();
    if (!value) return;
    if (range && typeof CSS !== "undefined" && "highlights" in CSS) CSS.highlights.set("chat-annotation", new Highlight(range));
    props.onEditing(true);
    setDraft(value);
    setNote("");
    queueMicrotask(() => { place(); queueMicrotask(() => editor?.focus()); });
  };
  const add = (event: SubmitEvent) => {
    event.preventDefault();
    const value = draft();
    if (!value || !note().trim()) return;
    addDraftAnnotation(props.chatId, { quote: value.quote, entryId: value.entryId, note: note().trim() });
    dismiss();
    window.getSelection()?.removeAllRanges();
  };

  return <Show when={selected() || draft()}>
    <Portal>
      <div ref={popup} class="t-annotation-popover" role={draft() ? "group" : "toolbar"} aria-label={draft() ? "Annotate selected text" : "Text selection"}
        data-below={position().below ? "true" : undefined}
        style={{ left: `${position().left}px`, top: `${position().top}px`, visibility: position().visible ? "visible" : "hidden" }}>
        <Show when={draft()} fallback={<button type="button" class="t-annotate-trigger" onMouseDown={event => event.preventDefault()} onClick={begin}><Icon name="pen" size={14} />Annotate</button>}>
          <form onSubmit={add}>
            <textarea ref={editor} aria-label="Annotation" value={note()} onInput={event => { setNote(event.currentTarget.value); place(); }} placeholder="Add a note…" rows={2} required />
            <button type="submit" class="t-annotation-add" aria-label="Add to composer" title="Add to composer" disabled={!note().trim()}><Icon name="arrow-up" size={13} /></button>
          </form>
        </Show>
      </div>
    </Portal>
  </Show>;
}
