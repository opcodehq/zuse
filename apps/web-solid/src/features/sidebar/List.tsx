// The virtualized session list: Pinned, custom sections, then project, device or flat rows.
// Every item has an exact height from the model, so nothing is measured.
import { anchorShift, isChatItem, offsetOf } from "./anchor";
import { CloudActivityRow } from "./CloudActivityRow";
import { state } from "@/core/store";
import { revealChatId, setRevealChatId, sidebarVisible, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { createVirtualizer, defaultRangeExtractor } from "@/ui/virtualizer";
import { ContextMenu } from "@kobalte/core/context-menu";
import { type JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, onSettled, Show, Switch, untrack } from "solid-js";
import { newCloudChat } from "@/features/composer/cloud";
import { newChat } from "./actions";
import { dropHandlers, endDrag, startGroupDrag, takeDropPoint, type DropTarget } from "./drag";
import { EntriesMenu, MenuEntries, projectEntries, sectionEntries, threadGroupEntries } from "./menus";
import { type Item, layout, setSettledLimit, projectRemotes, representative, shelfLabel, spaceName } from "./model";
import { nextActivityWake } from "./activity";
import { dragging, query, renaming } from "./overlay";
import { changeSection } from "./pins";
import { option, setOption, toggleCollapsed, toggleShelf, toggleThreadGroup } from "./prefs";
import { CloudRow, ProjectAvatar, Row } from "./Row";
import { RowHover } from "./RowHover";
import { now, refreshClock } from "./util";

type ItemOf<K extends Item["kind"]> = Extract<Item, { kind: K }>;

function Chevron(props: { open: boolean }) {
  return (
    <span class="sb-chev" data-open={props.open ? "true" : "false"}>
      <Icon name="alt-arrow-down" size={12} />
    </span>
  );
}

function Count(props: { count: number; show: boolean }) {
  return (
    <Show when={props.show}>
      <span class="sb-count" aria-label={`${props.count} sessions`}>{props.count}</span>
    </Show>
  );
}

function PinnedHeader(props: { item: ItemOf<"pinned"> }) {
  return (
    <div {...dropHandlers(() => ({ kind: "pinned" }), "sb-head")}>
      <button
        type="button"
        class="sb-head-toggle sb-focus"
        aria-expanded={(props.item.open) ? "true" : "false"}
        onClick={() => setOption("pinnedOpen", !props.item.open)}
      >
        <span class="sb-head-label">Pinned</span>
        <Count count={props.item.count} show={!props.item.open} />
        <span style={{ flex: 1 }} />
        <Chevron open={props.item.open} />
      </button>
    </div>
  );
}

/** An Activity shelf heading: lower shelves (and Pinned) collapse; Active always lists. */
function ShelfHeader(props: { item: ItemOf<"shelf"> }) {
  const label = () => shelfLabel(props.item.shelf);
  const toggle = () => (props.item.shelf === "pinned" ? setOption("pinnedOpen", !props.item.open) : toggleShelf(props.item.shelf));
  return (
    <div
      data-shelf={props.item.shelf}
      {...dropHandlers(() => (props.item.shelf === "pinned" ? { kind: "pinned" } : { kind: "shelf", shelf: props.item.shelf }), "sb-head")}
    >
      <Show
        when={props.item.collapsible}
        fallback={
          <span class="sb-head-toggle sb-focus" tabindex={0} role="heading" aria-level={3}>
            <span class="sb-head-label">{label()}</span>
            <span class="sb-count" aria-label={`${props.item.count} threads`}>{props.item.count}</span>
          </span>
        }
      >
        <button
          type="button"
          class="sb-head-toggle sb-focus"
          aria-expanded={props.item.open ? "true" : "false"}
          aria-label={`${label()}, ${props.item.count} ${props.item.count === 1 ? "thread" : "threads"}`}
          onClick={toggle}
        >
          <span class="sb-head-label">{label()}</span>
          <span class="sb-count">{props.item.count}</span>
          <span style={{ flex: 1 }} />
          <Chevron open={props.item.open} />
        </button>
      </Show>
    </div>
  );
}

function ThreadGroupHeader(props: { item: ItemOf<"threadGroup"> }) {
  const group = () => props.item.group;
  const shelf = () => props.item.shelf;
  const header = (rest: Record<string, unknown>): JSX.Element => (
    <div
      {...rest}
      data-tg-color={group().color ?? undefined}
      data-tg-open={props.item.hasVisibleMembers ? "true" : "false"}
      data-tg-active={props.item.active ? "true" : undefined}
      draggable="true"
      onDragStart={(e: DragEvent) => startGroupDrag(e, shelf(), group().id)}
      onDragEnd={endDrag}
      {...dropHandlers(() => ({ kind: "threadGroup", shelf: shelf(), groupId: group().id }), "sb-head sb-tgroup")}
    >
      <button
        type="button"
        class="sb-head-toggle sb-focus"
        aria-expanded={props.item.open ? "true" : "false"}
        aria-label={`${group().name}, ${props.item.count} ${props.item.count === 1 ? "thread" : "threads"}`}
        onClick={() => toggleThreadGroup(shelf(), group().id)}
      >
        <Chevron open={props.item.open} />
        <Show when={group().icon}>
          {(iconName) => (
            <span class="sb-tgroup-icon">
              <Icon name={iconName()} size={13} />
            </span>
          )}
        </Show>
        <span class="sb-head-label sb-tgroup-label">{group().name}</span>
        <span style={{ flex: 1 }} />
        <span class="sb-tgroup-trail">
          <Show
            when={!props.item.open && props.item.collapsedIndicator}
            fallback={<span class="sb-tgroup-count">{props.item.count}</span>}
          >
            {(ind) => <span class="sb-tgroup-dot" data-status={ind()} aria-label={ind()} />}
          </Show>
        </span>
      </button>
      <span class="sb-head-actions sb-tgroup-actions">
        <EntriesMenu
          label={`Group actions for ${group().name}`}
          entries={() => threadGroupEntries(shelf(), group().id)}
          trigger={(p) => (
            <button type="button" {...p} class="sb-act" title="Group options">
              <Icon name="more-horizontal" size={14} />
            </button>
          )}
        />
      </span>
    </div>
  );
  return (
    <ContextMenu modal={false}>
      <ContextMenu.Trigger as={(p: Record<string, unknown>) => header(p)} />
      <ContextMenu.Portal>
        <ContextMenu.Content class="menu" aria-label={`Actions for ${group().name}`}>
          <MenuEntries entries={untrack(() => threadGroupEntries(shelf(), group().id))} />
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu>
  );
}

function SectionHeader(props: { item: ItemOf<"section"> }) {
  const section = () => props.item.section;
  return (
    <div {...dropHandlers(() => ({ kind: "section", id: section().id }), "sb-head")}>
      <button
        type="button"
        class="sb-head-toggle sb-focus"
        aria-expanded={(!section().collapsed) ? "true" : "false"}
        onClick={() => changeSection({ action: "collapse", id: section().id, collapsed: !section().collapsed })}
      >
        <span class="sb-head-label">{section().name}</span>
        <Count count={props.item.count} show={section().collapsed} />
        <span style={{ flex: 1 }} />
      </button>
      <span class="sb-head-actions">
        <EntriesMenu
          label="Section options"
          entries={() => sectionEntries(section().id)}
          trigger={(p) => (
            <button type="button" {...p} class="sb-act" title="Section options">
              <Icon name="more-horizontal" size={14} />
            </button>
          )}
        />
        <Chevron open={!section().collapsed} />
      </span>
    </div>
  );
}

function GroupHeader(props: { item: ItemOf<"group"> }) {
  const space = () => (props.item.spaceId ? state.spaces[props.item.spaceId] : undefined);
  const showIcon = () => props.item.project && option("showProjectIcon") && (!!space() || !!props.item.cloud);
  const toggle = () => toggleCollapsed(props.item.groupKey);
  const header = (rest: Record<string, unknown>): JSX.Element => (
    <div {...rest} data-project={props.item.project ? "true" : undefined} {...dropHandlers(() => ({ kind: "regular" }), "sb-head")}>
      <button type="button" class="sb-head-toggle sb-focus" aria-expanded={(props.item.open) ? "true" : "false"} onClick={toggle}>
        <Show
          when={props.item.project}
          fallback={
            <>
              <span class="sb-head-label">{props.item.label}</span>
              <Count count={props.item.count} show={!props.item.open} />
              <span style={{ flex: 1 }} />
              <Chevron open={props.item.open} />
            </>
          }
        >
          <span class="sb-lead" data-icon={showIcon() ? "true" : undefined}>
            <Show when={showIcon()}>
              <span class="sb-lead-icon">
                <Show when={space()} fallback={<ProjectAvatar name={props.item.label.split("/").pop()!} remotes={[props.item.cloud?.repository]} />}>
                  {(s) => <ProjectAvatar name={spaceName(representative(s()))} remotes={projectRemotes(s())} />}
                </Show>
              </span>
            </Show>
            <span class="sb-lead-chev">
              <Chevron open={props.item.open} />
            </span>
          </span>
          <span class="sb-head-label">{props.item.label}</span>
          <Count count={props.item.count} show={!props.item.open} />
          <span style={{ flex: 1 }} />
        </Show>
      </button>
      <Show when={props.item.project && props.item.spaceId}>
        {(spaceId) => (
          <span class="sb-head-actions">
            <EntriesMenu
              label={`Project settings for ${props.item.label}`}
              entries={() => projectEntries(spaceId())}
              placement="bottom-start"
              trigger={(p) => (
                <button type="button" {...p} class="sb-act" title="Project settings">
                  <Icon name="settings" size={14} />
                </button>
              )}
            />
            <button
              type="button"
              class="sb-act"
              title="New chat in project"
              aria-label={`New chat in ${props.item.label}`}
              onClick={() => newChat(props.item.groupKey)}
            >
              <Icon name="pen-new-square" size={14} />
            </button>
          </span>
        )}
      </Show>
      <Show when={props.item.cloud}>
        {(project) => (
          <span class="sb-head-actions">
            <button type="button" class="sb-act" title="New chat in project" aria-label={`New chat in ${props.item.label}`} onClick={() => newCloudChat(project().projectId)}>
              <Icon name="pen-new-square" size={14} />
            </button>
          </span>
        )}
      </Show>
    </div>
  );
  return (
    <Show when={props.item.project && props.item.spaceId} fallback={header({})}>
      {(spaceId) => (
        <ContextMenu modal={false}>
          <ContextMenu.Trigger as={(p: Record<string, unknown>) => header(p)} />
          <ContextMenu.Portal>
            <ContextMenu.Content class="menu" aria-label={`Actions for ${props.item.label}`}>
              <MenuEntries entries={untrack(() => projectEntries(spaceId()))} />
            </ContextMenu.Content>
          </ContextMenu.Portal>
        </ContextMenu>
      )}
    </Show>
  );
}

function Note(props: { item: ItemOf<"note"> }) {
  const zone = () => props.item.zone;
  return (
    <Show when={zone()} fallback={<div class="sb-note">{props.item.text}</div>}>
      {(z) => (
        <div
          data-drop={dragging() ? "true" : undefined}
          {...dropHandlers(() => {
            const current = z();
            return current.kind === "section" ? { kind: "section", id: current.id }
              : current.kind === "pinned" ? { kind: "pinned" }
                : current.kind === "shelf" ? { kind: "shelf", shelf: current.shelf } : { kind: "regular" };
          }, "sb-note")}
        >
          {props.item.text}
        </div>
      )}
    </Show>
  );
}

/** Rows take drops on the whole list item, so the gap between two rows is part of the drop zone. */
function rowTarget(item: Item): DropTarget | null {
  if (item.kind === "row") return { kind: "row", chatId: item.chatId, zone: item.zone };
  if (item.kind === "cloud") return { kind: "row", chatId: item.entry.id, zone: item.entry.shelf === "pinned" ? { kind: "pinned" } : { kind: "shelf", shelf: item.entry.shelf } };
  return null;
}

function groupedRowMeta(item: Item) {
  if ((item.kind === "row" || item.kind === "cloud") && item.groupId) {
    return {
      color: item.groupColor ?? undefined,
      last: !!item.lastInGroup,
      active: !!item.groupActive,
      compact: item.kind === "row" ? !item.twoLine : item.size - item.top <= 30,
    };
  }
  return null;
}

function ItemView(props: { item: Item; search: boolean }) {
  const grp = () => groupedRowMeta(props.item);
  return (
    <div
      data-item-key={props.item.key}
      data-in-group={grp() ? "true" : undefined}
      data-last-in-group={grp()?.last ? "true" : undefined}
      data-tg-color={grp()?.color}
      style={{ "padding-top": `${props.item.top}px`, height: `${props.item.size}px`, "--sb-gap": `${props.item.top}px` }}
      {...dropHandlers(() => rowTarget(props.item), "sb-item")}
    >
      <Show when={grp()}>
        {(g) => (
          <span
            class="sb-tgroup-wire"
            data-compact={g().compact ? "true" : undefined}
            data-active={g().active ? "true" : undefined}
            aria-hidden="true"
          >
            <Show when={!g().last}><span class="sb-tgroup-rail" /></Show>
            <span class="sb-tgroup-elbow" />
          </span>
        )}
      </Show>
      <Switch>
        <Match when={props.item.kind === "cloud" && props.item}>{item => <CloudActivityRow entry={item().entry} height={item().size - item().top} />}</Match>
        <Match when={props.item.kind === "more"}><button type="button" class="sb-head-toggle sb-focus" onClick={() => setSettledLimit(value => value + 25)}>Show more</button></Match>
        <Match when={props.item.kind === "row" && props.item}>{(item) => <Row item={item()} search={props.search} />}</Match>
        <Match when={props.item.kind === "group" && props.item}>{(item) => <GroupHeader item={item()} />}</Match>
        <Match when={props.item.kind === "section" && props.item}>{(item) => <SectionHeader item={item()} />}</Match>
        <Match when={props.item.kind === "shelf" && props.item}>{(item) => <ShelfHeader item={item()} />}</Match>
        <Match when={props.item.kind === "threadGroup" && props.item}>{(item) => <ThreadGroupHeader item={item()} />}</Match>
        <Match when={props.item.kind === "pinned" && props.item}>{(item) => <PinnedHeader item={item()} />}</Match>
        <Match when={props.item.kind === "note" && props.item}>{(item) => <Note item={item()} />}</Match>
        <Match when={props.item.kind === "cloudThread" && props.item}>{(item) => <CloudRow item={item()} />}</Match>
      </Switch>
    </div>
  );
}

const PADDING_START = 4;
const PADDING_END = 16;
const LIST_PADDING = PADDING_START + PADDING_END;

/** Keys that scroll a scroll container when no text field has focus. */
const SCROLL_KEYS = new Set(["PageUp", "PageDown", "Home", "End", "ArrowUp", "ArrowDown", " "]);

/** The list is the tail of the sidebar slab: `scroller` is the slab, `margin` the height of the content above the list, `height` the slab height. */
export function List(props: { scroller: () => HTMLElement | undefined; margin: number; height: number }) {
  const model = createMemo(() => layout({ at: now(), query: query(), dragging: !!dragging() }));
  // The Activity spacer takes whatever height the slab leaves below the content above the list, so
  // the lower shelves rest at the bottom when there is room and everything scrolls naturally when there isn't.
  const viewport = () => props.height - props.margin;
  const items = createMemo(() => {
    const list = model().items;
    if (!list.some((item) => item.kind === "spacer")) return list;
    const used = list.reduce((sum, item) => sum + item.size, 0) + LIST_PADDING;
    const fill = Math.max(0, viewport() - used);
    return list.map((item) => (item.kind === "spacer" ? { ...item, size: fill } : item));
  });
  const byKey = createMemo(() => new Map(items().map((item) => [item.key, item])));
  // Drop zones appear and leave with the drag. Scroll by the height they add above the dragged row,
  // so the row stays under the pointer. A drop scrolls so the chat lands where the pointer let go.
  let shown = untrack(items);
  let anchor: string | null = null;
  createEffect(() => ({ list: items(), id: dragging() }), ({ list, id }) => {
    const before = shown;
    shown = list;
    const target = id ?? anchor;
    anchor = id;
    const point = id ? null : takeDropPoint();
    const slab = props.scroller();
    if (!target || !slab || before === list) return;
    if (point) {
      // A drop leaves the chat where the line showed, whatever moved above it. Without a line, the item under the pointer stays.
      const landed = point.lineY === null ? null : offsetOf(list, isChatItem(point.chatId));
      if (landed !== null) {
        // A chat dragged down inside its own list leaves a gap that closes, so the rows below the line already stay.
        // It lands above the line then. A chat that leaves one list for another adds its height there, below the line.
        const size = list.find(isChatItem(point.chatId))!.size;
        const from = offsetOf(before, isChatItem(point.chatId));
        const edge = before.find((item) => item.key === point.key);
        const line = edge && point.edge ? offsetOf(before, (item) => item === edge)! + (point.edge === "bottom" ? edge.size : 0) : null;
        const zone = (item: Item | undefined) => (item?.kind === "row" || item?.kind === "note" ? JSON.stringify(item.zone) : null);
        const same = zone(edge) !== null && zone(edge) === zone(before.find(isChatItem(point.chatId)));
        const above = same && from !== null && line !== null && from + size <= line;
        slab.scrollTop = props.margin + PADDING_START + landed + (above ? size : 0) - (point.lineY! - slab.getBoundingClientRect().top);
      }
      else if (point.key) slab.scrollTop += anchorShift(before, list, (item) => item.key === point.key);
      return;
    }
    slab.scrollTop += anchorShift(before, list, isChatItem(target));
  });
  const virtualizer = createVirtualizer({
    get count() {
      return items().length;
    },
    getScrollElement: () => props.scroller() ?? null,
    get scrollMargin() {
      return props.margin;
    },
    estimateSize: (index) => items()[index]?.size ?? 28,
    // A fresh key function per layout is what makes the virtualizer re-measure: a reorder or a
    // height change at the same count would otherwise keep stale keys and offsets.
    get getItemKey() {
      const staticList = items();
      return (index: number) => staticList[index]?.key ?? index;
    },
    overscan: 12,
    // Keep drag sources and the rename field mounted when they scroll out of view.
    get rangeExtractor() {
      const dragId = dragging();
      const renameId = renaming();
      const keep = items().flatMap((item, index) =>
        (item.kind === "row" && (item.chatId === dragId || item.chatId === renameId)) ||
        (item.kind === "cloud" && item.entry.id === dragId) ? [index] : []);
      return (range: Parameters<typeof defaultRangeExtractor>[0]) => [...new Set([...defaultRangeExtractor(range), ...keep])].sort((a, b) => a - b);
    },
    // Vertical padding lives here, not in CSS, so scrolled-to rows land exactly; the scroll
    // padding keeps them clear of the edge fades. The top matches desktop's SIDEBAR_LIST_PAD_TOP.
    paddingStart: PADDING_START,
    paddingEnd: PADDING_END,
    scrollPaddingStart: 12,
    scrollPaddingEnd: 24,
  });

  // Keyed by item key, so a row keeps its DOM node while items above it come and go.
  // Virtual items carry their own key: right after the list changes they can lag a tick, and
  // reading keys by index then would unmount rows that only moved.
  const placement = createMemo(() => {
    const map = new Map<string, { index: number; start: number }>();
    for (const virtual of virtualizer.getVirtualItems()) {
      if (typeof virtual.key === "string") map.set(virtual.key, { index: virtual.index, start: virtual.start });
    }
    return map;
  });
  const visibleKeys = createMemo(() => [...placement().keys()], { equals: (a, b) => a.length === b.length && a.every((k, i) => k === b[i]) });

  // Wait until the sidebar is visible before restoring the selected chat.
  // Content above the list can change while the sidebar is hidden.
  const [mounted, setMounted] = createSignal(false);
  onSettled(() => { setMounted(true); });
  let firstSelection = true;
  let lastSelection: string | null | undefined;
  let selectionFrame: number | undefined;
  const rowIndex = (selected: string | null | undefined) =>
    selected ? items().findIndex((item) => (item.kind === "row" && item.chatId === selected) || (item.kind === "cloud" && item.entry.id === selected)) : -1;
  createEffect(() => {
    const id = view.selectedChatId;
    const open = id ? state.chats[id] : undefined;
    const selected = open?.threadId ?? id;
    return {
      id: selected,
      index: rowIndex(selected),
      ready: mounted() && props.height > 0 && sidebarVisible(),
      margin: props.margin,
      revealing: !!id && revealChatId() === id,
    };
  }, ({ id, index, ready, revealing }) => {
    cancelAnimationFrame(selectionFrame ?? 0);
    if (!ready || id === lastSelection) return;
    if (!id) {
      firstSelection = false;
      lastSelection = null;
      return;
    }
    // The reveal below owns the scroll of a chat the user just created.
    if (revealing) {
      firstSelection = false;
      lastSelection = id;
      return;
    }
    if (index < 0) return;
    // Center the restored chat once. Later selections only need to be visible.
    selectionFrame = requestAnimationFrame(() => {
      virtualizer.scrollToIndex(index, { align: firstSelection ? "center" : "auto" });
      firstSelection = false;
      lastSelection = id;
    });
  });
  // A chat the user just created: its row moves while the run starts, so each layout change
  // centers it again. Leaving the chat or scrolling the sidebar by hand ends this.
  let revealFrame: number | undefined;
  createEffect(() => {
    const id = revealChatId();
    const open = id ? state.chats[id] : undefined;
    const selected = open?.threadId ?? id;
    return {
      id,
      selected,
      current: view.selectedChatId,
      index: rowIndex(selected),
      ready: mounted() && props.height > 0 && sidebarVisible(),
      margin: props.margin,
    };
  }, ({ id, selected, current, index, ready }) => {
    cancelAnimationFrame(revealFrame ?? 0);
    if (!id) return;
    if (current !== id) {
      setRevealChatId(null);
      return;
    }
    if (!ready || index < 0) return;
    revealFrame = requestAnimationFrame(() => {
      const latest = rowIndex(selected);
      if (latest >= 0) virtualizer.scrollToIndex(latest, { align: "center" });
    });
  });
  createEffect(() => (revealChatId() ? props.scroller() : undefined), (slab) => {
    if (!slab) return;
    // Only input that scrolls the sidebar ends the reveal: a click or a typed letter does not.
    const stop = () => setRevealChatId(null);
    // A press on the slab itself, beyond its content width, is a press on its scrollbar.
    const press = (event: PointerEvent) => { if (event.target === slab && event.offsetX > slab.clientWidth) stop(); };
    const pressKey = (event: KeyboardEvent) => {
      const typing = event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement;
      if (!typing && SCROLL_KEYS.has(event.key)) stop();
    };
    slab.addEventListener("wheel", stop, { passive: true });
    slab.addEventListener("touchmove", stop, { passive: true });
    slab.addEventListener("pointerdown", press, { passive: true });
    slab.addEventListener("keydown", pressKey, { passive: true });
    return () => {
      slab.removeEventListener("wheel", stop);
      slab.removeEventListener("touchmove", stop);
      slab.removeEventListener("pointerdown", press);
      slab.removeEventListener("keydown", pressKey);
    };
  });
  onCleanup(() => cancelAnimationFrame(revealFrame ?? 0));
  onCleanup(() => cancelAnimationFrame(selectionFrame ?? 0));
  // A new query shows the first result. When the content above the list is taller than the slab, scroll to the search box instead of the very top, so it stays in view.
  createEffect(query, () => {
    const slab = props.scroller();
    if (!slab) return;
    const search = slab.querySelector<HTMLElement>(".sb-search");
    slab.scrollTop = search && props.margin > props.height ? search.offsetTop : 0;
  }, { defer: true });

  // Activity: look again when the nearest exit grace ends, so a finished thread leaves Working
  // even when no new data arrives.
  let wakeTimer: ReturnType<typeof setTimeout> | undefined;
  createEffect(() => (model().mode === "activity" ? nextActivityWake(Date.now()) : null), (next) => {
    clearTimeout(wakeTimer);
    if (next !== null) wakeTimer = setTimeout(refreshClock, Math.max(0, next - Date.now()) + 30);
  });
  onCleanup(() => clearTimeout(wakeTimer));

  /** Up/Down move between rows and headings; virtualized targets are scrolled in first. */
  const onKeyDown = (event: KeyboardEvent) => {
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
    const target = event.target as HTMLElement;
    if (!target.classList.contains("sb-focus")) return;
    const host = target.closest<HTMLElement>("[data-index]");
    if (!host) return;
    event.preventDefault();
    const list = items();
    const focusable = (i: number) => list[i] && list[i]!.kind !== "note" && list[i]!.kind !== "spacer";
    let index = Number(host.dataset.index);
    const step = event.key === "ArrowDown" || event.key === "Home" ? 1 : -1;
    if (event.key === "Home") index = -1;
    if (event.key === "End") index = list.length;
    do index += step;
    while (index >= 0 && index < list.length && !focusable(index));
    if (index < 0 || index >= list.length) return;
    virtualizer.scrollToIndex(index, { align: "auto" });
    requestAnimationFrame(() => props.scroller()?.querySelector<HTMLElement>(`[data-index="${index}"] .sb-focus`)?.focus());
  };

  return (
    <div
      class="sb-list"
      role="navigation"
      aria-label={model().mode === "search" ? "Search results" : model().mode === "activity" ? "Activity" : "Threads"}
      onKeyDown={onKeyDown}
    >
      <div style={{ height: `${virtualizer.getTotalSize()}px`, position: "relative" }}>
        <For each={visibleKeys()}>
          {(key) => {
            const place = () => placement().get(key);
            // The item leaves byKey a moment before this row goes. Show would throw when its handlers read the item then, so keep the last one.
            const item = createMemo<Item | undefined>((last) => byKey().get(key) ?? last);
            return (
              <div class="sb-vitem" data-index={place()?.index} style={{ transform: `translateY(${(place()?.start ?? 0) - props.margin}px)` }}>
                <Show when={byKey().has(key)}><ItemView item={item()!} search={model().mode === "search"} /></Show>
              </div>
            );
          }}
        </For>
      </div>
      <RowHover list={props.scroller} />
    </div>
  );
}

