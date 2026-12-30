// The chat transcript: conversation tabs, a virtualized message list that sticks to the bottom while it streams,
// the outline rail, "Jump to latest", and the docked answer surface for the agent's open request.
import { registerShortcut } from "@/core/keys";
import { messageTarget } from "@/core/messageTarget";
import type { SessionMessageEntry } from "@/core/protocol";
import { viewOnly } from "@/core/shared-view";
import { state } from "@/core/store";
import { openChat, view } from "@/core/view";
import { chatProvider } from "@/ui/harness";
import { Icon } from "@/ui/Icon";
import { MessageShapes } from "@/ui/MessageShapes";
import { createVirtualizer, defaultRangeExtractor } from "@/ui/virtualizer";
import { createEffect, createMemo, createSignal, For, onCleanup, onSettled, Show, snapshot as snapshotStore, untrack } from "solid-js";
import { conversationTabs } from "./actions";
import { Entry, type EntryContext } from "./Entry";
import { FindBar, type FindHost } from "./Find";
import { InputDock, pendingInput } from "./Input";
import { TurnStatus, WorkingTrailer } from "./parts";
import { Rail, RAIL_MIN_WIDTH, railTicks } from "./Rail";
import { RewindQuestion } from "./Rewind";
import { ActivityGroup } from "./Activity";
import { activityEvents, slotEvents } from "./events";
import { chatReferences, ownerIntern, WaitingBar } from "./ReferenceMarkdown";
import { ConversationTabs } from "./Tabs";
import { Annotations } from "./Annotations";
import { AT_BOTTOM_PX, nextPinned } from "./pin";
import { turnsOf } from "./turn";
import { entryForNode, selectionWindow } from "./selection";
import { pendingEntries, unrunEntries } from "@/features/composer/messages";
import { placed } from "@/features/composer/messages/unrun";
import { StartedAt } from "@/features/interns/StartedAt";
import { coordinatorOf } from "@/features/interns/state";
import "./transcript.css";

const JUMP_SHOW_PX = 320;
/** A scroll counts as the user's when it follows their input this closely. */
const INTENT_MS = 400;
/** Entries carry their own 16px above. */
const PAD_TOP = 0;
/** Phones give up desktop's wide side gutters. */
const NARROW = 480;
const PAD_BOTTOM = 32;
/** Desktop GLIDE_MAX_VIEWPORTS: farther targets jump instead of gliding. */
const GLIDE_VIEWPORTS = 2.5;

interface Viewport {
  pinned: boolean;
  anchor: string | null;
  offset: number;
}
/** Per-chat reading positions, so returning to a chat lands where it was left. */
const viewports = new Map<string, Viewport>();
const MAX_VIEWPORTS = 256;

// Desktop SelectTab1..8 and SelectLastTab (crates/protocol/src/keybindings.rs); where the browser keeps
// these keys for its own tabs, the strip stays reachable with the keyboard.
for (let n = 1; n <= 9; n++)
  registerShortcut({
    keys: `mod+${n}`,
    label: n === 9 ? "Go to last tab" : `Go to tab ${n}`,
    inInputs: true,
    when: () => !viewOnly(),
    run: () => {
      const open = (view.route.kind === "chat" || view.route.kind === "interns") ? conversationTabs()?.open : undefined;
      const chat = open && (n === 9 ? open[open.length - 1] : open[n - 1]);
      if (chat) openChat(chat.id);
    },
  });

export function Transcript(props: { showTabs?: boolean }) {
  return (
    <div class="t-root">
      <Show when={props.showTabs !== false}><ConversationTabs /></Show>
      <Show when={state.transcript?.chatId} keyed>
        {(chatId) => <ChatTranscript chatId={chatId} />}
      </Show>
    </div>
  );
}

function estimate(entry: SessionMessageEntry | undefined) {
  if (!entry) return 120;
  let chars = 0;
  let blocks = 0;
  for (const part of entry.parts) {
    if (part.kind === "text") chars += part.text.length;
    else blocks++;
  }
  const lines = Math.ceil(chars / 90);
  return entry.role === "user" ? 60 + Math.min(lines, 5) * 22 : 56 + lines * 22 + Math.min(blocks, 1) * 30;
}

function ChatTranscript(props: { chatId: string }) {
  let scroller!: HTMLDivElement;
  let inner!: HTMLDivElement;
  // Hold the displayed document while selecting; engine frames keep arriving in the store.
  // Replacing a streamed part or folding a completed turn must not remove selected nodes.
  const [selectionSnapshot, setSelectionSnapshot] = createSignal<readonly SessionMessageEntry[] | null>(null);
  /** The transcript, with the messages that ended without a row of their own where they were sent. */
  const merged = createMemo(() => { const extra = unrunEntries(props.chatId); const held = state.transcript?.messages ?? []; return extra.length ? placed(held, extra) : held; });
  const messages = () => selectionSnapshot() ?? merged();
  const freezeSelection = () => {
    if (!selectionSnapshot()) setSelectionSnapshot(snapshotStore(messages()));
  };
  // Keyed by chat above, so the chat never changes under this component.
  // A search result opens at its message instead of where the chat was left.
  const saved = untrack(() => (messageTarget()?.chatId === props.chatId ? undefined : viewports.get(props.chatId)));
  const [pinned, setPinned] = createSignal(saved?.pinned ?? true);
  const [jump, setJump] = createSignal(false);
  const [width, setWidth] = createSignal(0);
  const [height, setHeight] = createSignal(0);
  const [topIndex, setTopIndex] = createSignal(0);
  let intentAt = 0;
  let dragging = false;
  const [annotating, setAnnotating] = createSignal(false);
  const [heldSelection, setHeldSelection] = createSignal<number[] | null>(null);
  const holdSelection = (indices: number[] | null) => {
    if (indices) {
      freezeSelection();
      setHeldSelection(indices);
    } else if (!dragging) {
      setHeldSelection(null);
      setSelectionSnapshot(null);
    }
  };
  onSettled(() => {
    const release = () => {
      dragging = false;
      if (!annotating() && window.getSelection()?.isCollapsed) {
        setHeldSelection(null);
        setSelectionSnapshot(null);
      }
    };
    // Without annotations nothing else notices a selection the keyboard cleared.
    const cleared = () => { if (viewOnly() && !dragging) release(); };
    document.addEventListener("selectionchange", cleared);
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    window.addEventListener("blur", release);
    return () => {
      document.removeEventListener("selectionchange", cleared);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
      window.removeEventListener("blur", release);
    };
  });
  // Estimates only seed unmeasured rows; computing one per entry once keeps a new message O(1) here.
  const estimates = new Map<string, number>();
  let restored = !saved || saved.pinned;

  // The virtualizer walks every row on each count change; it reads plain rows, not store proxies.
  let rows: readonly SessionMessageEntry[] = [];
  const virtualizer = createVirtualizer({
    get count() {
      rows = snapshotStore(messages());
      return messages().length;
    },
    getScrollElement: () => scroller,
    estimateSize: (index) => {
      const entry = rows[index];
      if (!entry) return 120;
      let size = estimates.get(entry.id);
      if (size === undefined) estimates.set(entry.id, (size = estimate(entry)));
      return size;
    },
    getItemKey: (index) => rows[index]?.id ?? index,
    get rangeExtractor() {
      const staticHeld = heldSelection();
      return (range: Parameters<typeof defaultRangeExtractor>[0]) => selectionWindow(defaultRangeExtractor(range), staticHeld, range.count);
    },
    overscan: 4,
    paddingStart: view.route.kind === "interns" ? 60 : PAD_TOP,
    paddingEnd: view.route.kind === "interns" ? 12 : PAD_BOTTOM,
  });

  const distance = () => scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight;
  const toBottom = () => {
    scroller.scrollTop = scroller.scrollHeight;
  };

  const readPosition = () => {
    const d = distance();
    const item = virtualizer.getVirtualItemForOffset(scroller.scrollTop + PAD_TOP);
    if (item) setTopIndex(item.index);
    setJump((shown) => d > (shown ? AT_BOTTOM_PX : JUMP_SHOW_PX) && !pinned());
    return d;
  };

  let lastTop = 0;
  let lastDistance = 0;
  const onScroll = () => {
    const d = distance();
    const top = scroller.scrollTop;
    // Layout and our own writes never unpin; only the user's own scroll away does.
    setPinned((was) => nextPinned(was, {
      distance: d, top, prevDistance: lastDistance, prevTop: lastTop, intent: performance.now() - intentAt < INTENT_MS,
    }));
    lastTop = top;
    lastDistance = d;
    readPosition();
  };
  const noteIntent = () => (intentAt = performance.now());
  const onKey = (e: KeyboardEvent) => {
    if (["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "].includes(e.key)) noteIntent();
  };

  // Growth while pinned follows the end in the same frame it lays out.
  const stick = () => {
    if (pinned() && restored && !heldSelection() && !dragging) {
      toBottom();
      // The scroll event for this write is still pending. The user's next move must compare with the new position.
      lastTop = scroller.scrollTop;
    }
    // Content that grows or shrinks moves the view by itself; the next scroll event must not read that as the user.
    lastDistance = distance();
    readPosition();
  };

  onSettled(() => {
    const cleanups: (() => void)[] = [];
    const resize = new ResizeObserver(() => {
      (() => {
        setWidth(scroller.clientWidth);
        // The scrollbar comes out of the right gutter, so the column stays centred over the composer.
        scroller.style.setProperty("--t-scrollbar", `${scroller.offsetWidth - scroller.clientWidth}px`);
        setHeight(scroller.clientHeight);
      })();
      stick();
    });
    resize.observe(scroller);
    resize.observe(inner);
    cleanups.push(() => resize.disconnect());

    // Editing text elsewhere can resize the composer for a moment inside one task. Android does this when the first
    // character replaces the line break at the end of a textarea. The scroller grows and clamps scrollTop, then shrinks
    // back. The observer sees the same size at the next frame, so nothing moves the view back to the end.
    let pinnedBeforeEdit = false;
    const edit = (event: Event) => event.target instanceof Element && !scroller.contains(event.target);
    const beforeEdit = (event: Event) => { if (edit(event)) pinnedBeforeEdit = pinned(); };
    const afterEdit = (event: Event) => {
      if (!edit(event) || !pinnedBeforeEdit) return;
      pinnedBeforeEdit = false;
      stick();
    };
    document.addEventListener("beforeinput", beforeEdit, true);
    document.addEventListener("input", afterEdit, true);
    cleanups.push(() => {
      document.removeEventListener("beforeinput", beforeEdit, true);
      document.removeEventListener("input", afterEdit, true);
    });

    return () => cleanups.forEach(cleanup => cleanup());
  });

  createEffect(() => virtualizer.getTotalSize(), () => queueMicrotask(stick));

  // Restore a saved reading position once the history has arrived.
  createEffect(() => state.transcript?.ready, () => {
    if (restored || !state.transcript?.ready || !saved?.anchor) return;
    const index = untrack(messages).findIndex((m) => m.id === saved.anchor);
    restored = true;
    if (index < 0) return void (toBottom());
    virtualizer.scrollToIndex(index, { align: "start" });
    // Rows above are only estimated until they render, so settle on the anchor row's real position over a few frames.
    let frames = 0;
    const settle = () => {
      const row = inner.querySelector<HTMLElement>(`[data-entry="${CSS.escape(saved.anchor!)}"]`);
      if (row) {
        const drift = row.getBoundingClientRect().top - scroller.getBoundingClientRect().top + saved.offset;
        if (Math.abs(drift) >= 1) scroller.scrollTop += drift;
        else if (frames > 1) return;
      }
      if (++frames < 8) requestAnimationFrame(settle);
    };
    requestAnimationFrame(settle);
  });
  createEffect(() => state.transcript?.ready, () => {
    if (state.transcript?.ready && !saved) restored = true;
  });

  onCleanup(() => {
    const item = virtualizer.getVirtualItemForOffset(scroller.scrollTop);
    viewports.delete(props.chatId);
    viewports.set(props.chatId, {
      pinned: pinned(),
      anchor: item ? String(item.key) : null,
      offset: item ? scroller.scrollTop - item.start : 0,
    });
    if (viewports.size > MAX_VIEWPORTS) viewports.delete(viewports.keys().next().value!);
  });

  const jumpToLatest = () => {
    // The button disappears once at the end; keep keyboard focus in the conversation instead of losing it.
    if (document.activeElement?.closest(".t-jump")) scroller.focus({ preventScroll: true });
    setPinned(true);
    setJump(false);
    const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduce) return toBottom();
    // Glide at most a couple of viewports; anything farther jumps close first.
    const glide = GLIDE_VIEWPORTS * scroller.clientHeight;
    if (distance() > glide) scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight - glide;
    scroller.scrollTo({ top: scroller.scrollHeight, behavior: "smooth" });
  };
  // A glide aims at the end measured when it began; rows measured on the way can leave it short.
  const onScrollEnd = () => {
    if (pinned() && !heldSelection() && !dragging && distance() > AT_BOTTOM_PX) toBottom();
  };
  const scrollToEntry = (index: number) => {
    // Picked from the rail's list, which closes and takes focus with it: continue reading from the conversation.
    if (!document.activeElement || document.activeElement === document.body) scroller.focus({ preventScroll: true });
    noteIntent();
    setPinned(false);
    const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
    // Rows far away are only estimated, so a long glide would aim at a moving target; jump there instead.
    const target = virtualizer.getOffsetForIndex(index, "start")?.[0] ?? 0;
    const near = Math.abs(target - scroller.scrollTop) < GLIDE_VIEWPORTS * scroller.clientHeight;
    virtualizer.scrollToIndex(index, { align: "start", behavior: near && !reduce ? "smooth" : "auto" });
  };

  const findHost: FindHost = {
    messages,
    topIndex,
    reveal: (index) => {
      noteIntent();
      setPinned(false);
      virtualizer.scrollToIndex(index, { align: "center" });
    },
    scroller: () => scroller,
    inner: () => inner,
    mounted: () => keys(),
  };

  const items = () => virtualizer.getVirtualItems();
  const keys = createMemo(() => items().map((item) => String(item.key)), {
    equals: (a, b) => a.length === b.length && a.every((v, i) => v === b[i]),
  });
  const byKey = createMemo(() => new Map(items().map((item) => [String(item.key), item])));
  const offsetTop = () => items()[0]?.start ?? 0;

  const chat = () => state.chats[props.chatId];
  const references = chatReferences(props);
  const activity = createMemo(() => slotEvents(activityEvents(ownerIntern(props.chatId), props.chatId), messages()));
  const turns = createMemo(() => turnsOf(messages()));
  const ctxFor = (index: () => number): EntryContext => ({
    chatId: props.chatId,
    device: () => chat()?.deviceId ?? null,
    harness: () => chatProvider(chat()?.config) ?? undefined,
    model: () => chat()?.config?.model ?? undefined,
    last: () => index() === messages().length - 1,
    // Files, threads and branches named in a shared chat have nothing to open.
    references: viewOnly() ? undefined : references,
    previous: () => messages()[index() - 1],
    turn: () => turns().get(messages()[index()]?.id ?? ""),
  });

  // Prompts only arrive or leave with the list's length, so the outline rebuilds from plain rows then.
  const ticks = createMemo(() => {
    const list = messages();
    void list.length;
    void list[list.length - 1]?.id;
    return railTicks(snapshotStore(list));
  });
  /** Sent to a cloud computer and not in its transcript yet. */
  const pending = createMemo(() => pendingEntries(props.chatId));
  const pendingCtx = ctxFor(() => messages().length);
  const empty = () => state.transcript?.ready && messages().length === 0 && !pending().length;
  const intern = () => view.route.kind === "interns";
  const awaiting = createMemo(() => intern() && pendingInput());
  const width_ = () => {
    const pref = Number(view.preferences.transcriptWidth);
    return Number.isFinite(pref) && pref >= 560 && pref <= 1200 ? pref : 736;
  };

  return (
    <div class="t-chat">
      <div class="t-viewport">
        <div
          ref={scroller}
          class="t-scroller"
          tabindex={0}
          role="region"
          aria-label="Conversation"
          aria-busy={(!state.transcript?.ready) ? "true" : "false"}
          style={{ "--t-column": `${width_()}px` }}
          data-narrow={width() > 0 && width() < NARROW ? "true" : undefined}
          onScroll={onScroll}
          onScrollEnd={onScrollEnd}
          onWheel={noteIntent}
          onTouchMove={noteIntent}
          onPointerDown={(event) => {
            noteIntent();
            const row = entryForNode(event.target as Node);
            if (event.button === 0 && row && !(event.target as Element).closest("button, a, input, textarea")) {
              dragging = true;
              freezeSelection();
              setHeldSelection([Number(row.dataset.index)]);
            }
          }}
          onKeyDown={onKey}
        >
          <div ref={inner} class="t-list" style={{ "padding-top": `${virtualizer.getTotalSize()}px` }}>
            <div class="t-window" style={{ transform: `translateY(${offsetTop()}px)` }}>
              <For each={keys()}>
                {(key) => {
                  const item = () => byKey().get(key);
                  const index = () => item()?.index ?? -1;
                  const entry = () => messages()[index()];
                  let row!: HTMLDivElement;
                  onSettled(() => virtualizer.measureElement(row));
                  return (
                    <div ref={row} class="t-row" data-index={index()} data-entry={key}>
                      <div class="t-column">
                        <Show when={index() === 0}><StartedAt chatId={props.chatId} /></Show>
                        <Show when={entry()}>{(e) => <Entry entry={e()} ctx={ctxFor(index)} />}</Show>
                        <Show when={entry() && activity().get(entry()!.id)}>{(events) => <ActivityGroup events={events()} chatId={props.chatId} references={references()} />}</Show>
                        <Show when={index() === messages().length - 1}>
                          <WorkingTrailer chatId={props.chatId} />
                          <Show when={!viewOnly() && !intern() && entry()?.role === "assistant" && entry()?.status !== "streaming" && state.sessions[props.chatId]?.status !== "working"}>
                            <WaitingBar chatId={props.chatId} references={references()} />
                          </Show>
                        </Show>
                      </div>
                    </div>
                  );
                }}
              </For>
            </div>
            <For each={pending().map(entry => entry.id)}>
              {id => (
                <div class="t-row" data-pending={id}>
                  <div class="t-column"><Show when={pending().find(entry => entry.id === id)}>{entry => <Entry entry={entry()} ctx={pendingCtx} />}</Show></div>
                </div>
              )}
            </For>
            <Show when={pending().length && state.sessions[props.chatId]?.status !== "working"}>
              <div class="t-row"><div class="t-column"><WorkingTrailer chatId={props.chatId} sending /></div></div>
            </Show>
          </div>
          <Show when={empty()}>
            <div class="t-empty" data-intern={coordinatorOf(props.chatId) ? "true" : undefined}>
              <StartedAt chatId={props.chatId} />
              <WorkingTrailer chatId={props.chatId} />
            </div>
          </Show>
          <Show when={!state.transcript?.ready && messages().length === 0 && !pending().length}>
            <MessageShapes />
          </Show>
        </div>
        <TurnStatus chatId={props.chatId} />
        <FindBar host={findHost} />
        <Show when={state.transcript?.notice}>
          {(notice) => <div class="t-notice-bar" role="status">{notice()}</div>}
        </Show>
        <Show when={width() >= RAIL_MIN_WIDTH && ticks().length >= 2}>
          <Rail ticks={ticks()} topIndex={topIndex()} height={height()} onPick={scrollToEntry} />
        </Show>
        <Show when={jump()}>
          <div class="t-jump-wrap">
            <button type="button" class="t-jump" aria-label="Jump to latest" onClick={jumpToLatest}>
              <Show when={state.sessions[props.chatId]?.status === "working"} fallback={<Icon name="alt-arrow-down" size={12} />}>
                <span class="t-jump-pulse" aria-hidden="true" />
              </Show>
              Jump to latest
            </button>
          </div>
        </Show>
      </div>
      <Show when={!viewOnly()}><RewindQuestion /></Show>
      <Show when={!viewOnly()}><Annotations mounted={keys} chatId={props.chatId} scroller={() => scroller} onSelection={holdSelection} onEditing={setAnnotating} /></Show>
      {/* What an Intern asks sits right above the message box, so it never scrolls away. */}
      <Show when={intern()} fallback={<Show when={!viewOnly()}><InputDock chatId={props.chatId} /></Show>}>
        <div class="zp-requests">
          <InputDock chatId={props.chatId} />
          <Show when={!awaiting() && state.transcript?.ready}><WaitingBar chatId={props.chatId} references={references()} /></Show>
        </div>
      </Show>
    </div>
  );
}
