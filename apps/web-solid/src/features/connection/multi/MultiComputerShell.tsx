import { ActivityRowActions } from "@/features/sidebar/ActivityRowActions";
import { option, setOption, shelfCollapsed, toggleShelf } from "@/features/sidebar/prefs";
import { EntriesMenu } from "@/features/sidebar/menus";
import { ProjectAvatar, DiffStat } from "@/features/sidebar/Row";
import { harnessIcon, harnessTint, now, timeAgo } from "@/features/sidebar/util";
import { TerminalSpinner } from "@/ui/loaders";
import { openCloudWorkspace } from "../cloud";
import { SHELVES, SHELF_LABEL } from "@/core/activity-model";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { Icon } from "@/ui/Icon";
import { toast, dismissToast, ToastRegion } from "@/ui/primitives";
import { describeLink, forget } from "../computers";
import { registerComputerAdder, type AddRequest } from "./navigation";
import { dispatchComputerAction, registerGlobalKeys, type ComputerAction, type GlobalKey } from "./bridge";
import { active, activateComputer, addRecipe, applyComputerSnapshot, computers, FRAME_PARAM, inComputerFrame, multiMode, nextThread, primaryRecipe, activityThreads, activityProjects, recipeKey, removeRecipe, stagePairing, type Recipe, type ThreadTarget } from "./model";
import "./multi.css";

export function MultiComputerShell(props: { children: JSX.Element }) {
  return <Show when={!inComputerFrame()} fallback={props.children}><ComputerHost>{props.children}</ComputerHost></Show>;
}
function ComputerHost(props: { children: JSX.Element }) {
  const frames = new Map<string, HTMLIFrameElement>();
  const ready = new Set<string>();
  const pending = new Map<string, ComputerAction[]>();
  const [query, setQuery] = createSignal("");
  const filter = () => option("activityProjectFilter");
  const setFilter = (value: string | null) => setOption("activityProjectFilter", value);
  const [settledLimit, setSettledLimit] = createSignal(10);
  const [dragged, setDragged] = createSignal<ThreadTarget | null>(null);
  const rowKey = (computer: string, id: string) => JSON.stringify([computer, id]);
  const [drawer, setDrawer] = createSignal(false);
  let search: HTMLInputElement | undefined;
  const selected = (computer: string, chat: string) => active() === computer && computers().find(value => value.id === computer)?.snapshot?.selected === chat;
  const rows = createMemo(() => {
    const pins = option("activityPinnedOrder");
    return activityThreads(computers(), query(), filter()).map(row => !option("showWorking") && row.shelf === "working" ? { ...row, shelf: "active" as const } : row).sort((a, b) => {
      if (a.shelf === "pinned" && b.shelf === "pinned") {
        const ai = pins.indexOf(rowKey(a.computer, a.id)), bi = pins.indexOf(rowKey(b.computer, b.id));
        if (ai >= 0 || bi >= 0) return (ai < 0 ? pins.length : ai) - (bi < 0 ? pins.length : bi);
      }
      return SHELVES.indexOf(a.shelf) - SHELVES.indexOf(b.shelf) || b.rank - a.rank || a.id.localeCompare(b.id) || a.computer.localeCompare(b.computer);
    });
  });
  const visible = (row: ReturnType<typeof activityThreads>[number]) => selected(row.computer, row.id) || (!shelfCollapsed(row.shelf) && (row.shelf !== "settled" || rows().filter(value => value.shelf === "settled").indexOf(row) < settledLimit()));
  createEffect(() => [query(), filter()] as const, () => { setSettledLimit(10); });
  const order = createMemo(() => rows().filter(visible).map(row => ({ computer: row.computer, chat: row.id })));
  const send = (computer: string, action: ComputerAction) => {
    activateComputer(computer); setDrawer(false);
    if (computer === "primary") { dispatchComputerAction(action); return; }
    const frame = frames.get(computer);
    if (frame?.contentWindow && ready.has(computer)) frame.contentWindow.postMessage({ type: "zuse.computer.action", frame: computer, action }, location.origin);
    else pending.set(computer, [...(pending.get(computer) ?? []), action]);
  };
  createEffect(() => computers().map(computer => ({ id: computer.id, expires: computer.snapshot?.undoExpires ?? 0 })), values => {
    const expires = Math.max(0, ...values.map(value => value.expires));
    for (const value of values) frames.get(value.id)?.contentWindow?.postMessage({ type: "zuse.computer.undo-window", frame: value.id, expires }, location.origin);
  });
  let remoteUndoToast: number | undefined;
  let remoteUndoTimer: ReturnType<typeof setTimeout> | undefined;
  createEffect(() => {
    const latest = [...computers()].sort((a, b) => (b.snapshot?.undoExpires ?? 0) - (a.snapshot?.undoExpires ?? 0))[0];
    return latest ? `${latest.id}\n${latest.snapshot?.undoExpires ?? 0}` : "";
  }, value => {
    clearTimeout(remoteUndoTimer);
    if (remoteUndoToast !== undefined) dismissToast(remoteUndoToast);
    const [id, expires] = value.split("\n");
    if (!id || id === "primary" || Number(expires) <= Date.now()) return;
    const remaining = Number(expires) - Date.now();
    remoteUndoToast = toast("Thread updated", "default", { label: "Undo", run: () => send(id, { kind: "undo", expires: Number(expires) }) }, remaining);
    remoteUndoTimer = setTimeout(() => { if (remoteUndoToast !== undefined) dismissToast(remoteUndoToast); }, remaining);
  });
  onCleanup(() => { clearTimeout(remoteUndoTimer); if (remoteUndoToast !== undefined) dismissToast(remoteUndoToast); });
  const pick = (target: ThreadTarget) => {
    const row = rows().find(row => row.computer === target.computer && row.id === target.chat);
    if (row?.cloud?.pendingLaunch) send(row.computer, { kind: "cloudLaunch" });
    else if (row?.cloud) {
      try { openCloudWorkspace({ workspaceId: row.cloud.workspaceId, ...row.cloud.owner }); }
      catch (error) { toast(error instanceof Error ? error.message : "Could not open cloud chat", "danger"); }
    } else send(target.computer, { kind: "chat", chat: target.chat });
  };
  const drop = (event: DragEvent, shelf: typeof SHELVES[number], anchor?: ReturnType<typeof activityThreads>[number]) => {
    const source = dragged();
    if (!source || !["pinned", "active", "settled"].includes(shelf)) return;
    event.preventDefault(); event.stopPropagation();
    const after = !!anchor && event.clientY > (event.currentTarget as HTMLElement).getBoundingClientRect().top + (event.currentTarget as HTMLElement).clientHeight / 2;
    if (shelf === "pinned") {
      const key = rowKey(source.computer, source.chat);
      const order = rows().filter(row => row.shelf === "pinned").map(row => rowKey(row.computer, row.id)).filter(id => id !== key);
      const at = anchor ? order.indexOf(rowKey(anchor.computer, anchor.id)) : -1;
      order.splice(at < 0 ? order.length : at + Number(after), 0, key);
      setOption("activityPinnedOrder", order);
    }
    send(source.computer, { kind: "drop", chat: source.chat, shelf: shelf as "pinned" | "active" | "settled", ...(anchor?.computer === source.computer ? after ? { after: anchor.id } : { before: anchor.id } : {}) });
    setDragged(null);
  };
  const dragOver = (event: DragEvent, shelf: typeof SHELVES[number]) => {
    if (dragged() && ["pinned", "active", "settled"].includes(shelf)) { event.preventDefault(); if (event.dataTransfer) event.dataTransfer.dropEffect = "move"; }
  };
  const globalKey = (key: GlobalKey) => {
    if (key.kind === "undo") {
      const latest = [...computers()].sort((a, b) => (b.snapshot?.undoExpires ?? 0) - (a.snapshot?.undoExpires ?? 0))[0];
      if (latest && (latest.snapshot?.undoExpires ?? 0) > Date.now()) send(latest.id, { kind: "undo", expires: latest.snapshot!.undoExpires! });
      return;
    }
    if (key.kind === "search") { setDrawer(true); queueMicrotask(() => search?.focus()); return; }
    if (key.kind === "sidebar") { setDrawer(!drawer()); return; }
    if (key.kind === "jump") { const target = order()[key.slot]; if (target) pick(target); return; }
    const selected = computers().find(value => value.id === active())?.snapshot?.selected;
    const target = nextThread(order(), selected ? { computer: active(), chat: selected } : null, key.forward);
    if (target) pick(target);
  };
  // eslint-disable-next-line solid/reactivity -- this callback runs only from captured keyboard events
  registerGlobalKeys(key => globalKey(key));
  const add = (request: AddRequest, controller: Recipe) => {
    if (request.kind === "paired") {
      const described = describeLink(request.link);
      if (!described) throw new Error("Enter a valid private pairing link.");
      stagePairing(described.id, request.link);
      addRecipe({ kind: "paired", pairId: described.id }, described.origin);
    } else addRecipe({ kind: "account", target: request.target, controller }, request.target.label);
  };
  registerComputerAdder(request => add(request, primaryRecipe()));
  const receive = (event: MessageEvent) => {
    if (event.origin !== location.origin || !event.data || typeof event.data.frame !== "string") return;
    const computer = computers().find(value => value.id === event.data.frame);
    if (!computer || frames.get(computer.id)?.contentWindow !== event.source) return;
    if (event.data.type === "zuse.computer.snapshot") {
      if (event.data.snapshot?.synced) ready.add(computer.id);
      applyComputerSnapshot(computer.id, event.data.snapshot);
      const queue = ready.has(computer.id) ? pending.get(computer.id) ?? [] : [];
      if (ready.has(computer.id)) pending.delete(computer.id);
      for (const action of queue) frames.get(computer.id)?.contentWindow?.postMessage({ type: "zuse.computer.action", frame: computer.id, action }, location.origin);
    } else if (event.data.type === "zuse.computer.add") {
      try { add(event.data.request as AddRequest, computer.recipe); } catch (error) { toast(error instanceof Error ? error.message : "Could not add computer", "danger"); }
    } else if (event.data.type === "zuse.computer.return") {
      if (computer.recipe.kind === "account") {
        const controller = computer.recipe.controller;
        const existing = computers().find(value => recipeKey(value.recipe) === recipeKey(controller));
        if (existing) activateComputer(existing.id); else addRecipe(controller, "Controller");
      } else activateComputer("primary");
    } else if (event.data.type === "zuse.computer.forget") {
      if (computer.recipe.kind === "paired") forget(computer.recipe.pairId);
      removeRecipe(computer.id);
    } else if (event.data.type === "zuse.computer.key" && computer.id === active()) globalKey(event.data.key as GlobalKey);
  };
  window.addEventListener("message", receive); onCleanup(() => window.removeEventListener("message", receive));
  createEffect(() => computers().map(computer => ({ id: computer.id, recipe: computer.recipe, catalog: computer.snapshot?.catalog, dirty: computer.snapshot?.dirty })), values => {
    for (const computer of values) {
      if (computer.id === "primary" || computer.recipe.kind !== "account" || computer.dirty) continue;
      const { target, controller } = computer.recipe;
      const catalog = values.find(value => recipeKey(value.recipe) === recipeKey(controller))?.catalog;
      if (catalog?.subject === target.expectedSubject && !catalog.environments.includes(target.environmentId)) removeRecipe(computer.id);
    }
    if (!values.some(value => value.id === active())) activateComputer("primary");
  });
  const frameUrl = (id: string) => { const url = new URL(location.href); url.hash = ""; url.searchParams.set(FRAME_PARAM, id); return url.href; };
  return <div class="mc-shell" data-multi={multiMode() ? "true" : undefined} data-drawer={drawer() ? "true" : undefined}>
    <Show when={multiMode()}>
      <button class="mc-mobile-open" aria-label="Show all computers" onClick={() => setDrawer(!drawer())}><Icon name="monitor" size={18} /></button>
      <aside class="mc-sidebar" aria-label="Projects across computers" onKeyDown={event => {
        if (event.key === "Escape") { setDrawer(false); search?.blur(); }
        else if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); globalKey({ kind: "cycle", forward: event.key === "ArrowDown" }); }
      }}>
        <div class="mc-actions">
          <button onClick={() => send(active(), { kind: "new" })}><Icon name="dither-chat" size={14} />New thread</button>
          <button onClick={() => send(active(), { kind: "newProject" })}><Icon name="dither-folder" size={14} />New project</button>
          <button onClick={() => send("primary", { kind: "settings", section: "devices" })}><Icon name="plus" size={14} />Connect computer</button>
        </div>
        <input ref={search} class="mc-search" aria-label="Search across computers" placeholder="Search all computers…" value={query()} onInput={event => setQuery(event.currentTarget.value)} />
        <div class="mc-activity-heading"><span>Activity</span><EntriesMenu label="Activity options" entries={() => [{ kind: "item", label: "Working section", checked: option("showWorking"), keepOpen: true, onSelect: () => setOption("showWorking", !option("showWorking")) }]} trigger={attrs => <button {...attrs} aria-label="Activity options"><Icon name="tuning" size={14} /></button>} /><button aria-label="New thread" onClick={() => send(active(), { kind: "new" })}><Icon name="plus" size={14} /></button></div>
        <label class="mc-project-filter"><Icon name="folder" size={13} /><select aria-label="Filter Activity by project" value={filter() ?? ""} onChange={event => setFilter(event.currentTarget.value || null)}><option value="">All projects</option><For each={activityProjects(computers())}>{project => <option value={project.key}>{project.name}</option>}</For></select></label>
        <div class="mc-projects mc-activity"><For each={SHELVES}>{shelf => {
          const members = () => rows().filter(row => row.shelf === shelf);
          const collapsible = shelf === "working" || shelf === "snoozed" || shelf === "settled";
          return <Show when={shelf === "active" || shelf === "settled" || members().length > 0 || (shelf === "pinned" && !!dragged())}>
            <section class="mc-shelf" data-shelf={shelf} data-dragging={dragged() ? "true" : undefined} onDragOver={event => dragOver(event, shelf)} onDrop={event => drop(event, shelf)}>
              <Show when={collapsible || dragged()}><Show when={collapsible} fallback={<div class="mc-shelf-heading">{SHELF_LABEL[shelf]}</div>}>
                <button class="mc-shelf-heading" aria-expanded={shelfCollapsed(shelf) ? "false" : "true"} onClick={() => toggleShelf(shelf)}>{SHELF_LABEL[shelf]} <span>{members().length}</span><Icon name={shelfCollapsed(shelf) ? "alt-arrow-right" : "alt-arrow-down"} size={12} /></button>
              </Show></Show>
              <For each={members().filter(visible)}>{row => <div class="mc-activity-row" data-compact={shelf === "snoozed" || shelf === "settled" ? "true" : undefined} draggable={row.connected && !row.cloud?.pendingLaunch ? "true" : "false"} onDragStart={event => { if (event.dataTransfer) { event.dataTransfer.setData("text/plain", rowKey(row.computer, row.id)); event.dataTransfer.effectAllowed = "move"; } requestAnimationFrame(() => setDragged({ computer: row.computer, chat: row.id })); }} onDragEnd={() => setDragged(null)} onDragOver={event => dragOver(event, shelf)} onDrop={event => drop(event, shelf, row)}>
                <button class="mc-thread" aria-current={selected(row.computer, row.id) ? "page" : undefined} data-computer={row.computer} data-chat={row.id} title={computers().find(computer => computer.id === row.computer)?.label} onClick={() => pick({ computer: row.computer, chat: row.id })}>
                  <ProjectAvatar name={row.project} remotes={row.remotes} />
                  <span class="mc-thread-body"><span class="mc-thread-title"><Show when={shelf === "pinned"}><span class="sb-pin-mark" role="img" aria-label="Pinned"><Icon name="pin" size={11} /></span></Show>{row.title}</span>
                  <Show when={shelf !== "snoozed" && shelf !== "settled"}><span class="mc-thread-meta"><span>{row.project}</span><Show when={row.branch}><span>{row.branch}</span></Show><Show when={row.cloud}><Icon name="dither-cloud" size={11} /></Show><Show when={row.metadata?.provider}>{provider => <span title={provider()} style={{ color: harnessTint(provider()) ?? undefined }}><Icon name={harnessIcon(provider())} size={11} /></span>}</Show><Show when={row.metadata?.pullRequest}>{pr => <span title={pr().state}>#{pr().number}</span>}</Show><Show when={row.metadata?.additions || row.metadata?.deletions}><DiffStat additions={row.metadata?.additions ?? 0} deletions={row.metadata?.deletions ?? 0} /></Show><Show when={!row.connected}><span>Offline</span></Show></span></Show></span>
                  <span class="mc-row-trail"><Show when={row.status === "working"} fallback={<span class="mc-indicator" data-status={row.status} />}><TerminalSpinner size={12} decorative /></Show><span class="mc-age" title={row.until ? `Snoozed until ${new Date(row.until).toLocaleString()}` : undefined}>{row.until ? new Date(row.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : row.at ? timeAgo(row.at, now()) : ""}</span></span>
                </button>
                <Show when={!row.cloud?.pendingLaunch}><div class="mc-row-actions"><ActivityRowActions quiet={shelf === "settled" || shelf === "snoozed"}
                  onAttention={request => send(row.computer, { kind: "attention", chat: row.id, request })}
                  onCustomSnooze={() => send(row.computer, { kind: "snoozeDialog", chat: row.id })}
                  more={<EntriesMenu label="More actions" entries={() => [
                    { kind: "item", label: shelf === "pinned" ? "Unpin" : "Pin", icon: "pin", onSelect: () => send(row.computer, { kind: "pin", chat: row.id, pinned: shelf !== "pinned" }) },
                    { kind: "item", label: "Archive", icon: "archive-minimalistic", onSelect: () => send(row.computer, { kind: "archive", chat: row.id, archived: true }) },
                  ]} trigger={attrs => <button {...attrs} type="button" aria-label="More actions"><Icon name="more-horizontal" size={13} /></button>} />}
                /></div></Show>
              </div>}</For>
              <Show when={shelf === "settled" && !shelfCollapsed(shelf) && members().length > settledLimit()}><button class="mc-show-more" onClick={() => setSettledLimit(value => value + 25)}>Show more</button></Show>
              <Show when={shelf === "active" && !members().length}><div class="mc-empty">{query() || filter() ? "No matching threads" : "Nothing needs you right now"}</div></Show>
            </section>
          </Show>;
        }}</For></div>
        <button class="mc-settings" onClick={() => send("primary", { kind: "settings" })}><Icon name="settings" size={14} />Settings</button>
      </aside>
    </Show>
    <div class="mc-outlets"><div class="mc-outlet" hidden={multiMode() && active() !== "primary"}>{props.children}</div>
      <For each={computers().filter(value => value.id !== "primary").map(computer => computer.id)}>{id => {
        onCleanup(() => { frames.delete(id); ready.delete(id); pending.delete(id); });
        return <iframe ref={element => { frames.set(id, element); }} class="mc-outlet mc-frame" title={computers().find(computer => computer.id === id)?.label ?? "Computer"} src={frameUrl(id)} hidden={active() !== id} />;
      }}</For>
    </div>
    <Show when={multiMode()}><ToastRegion /></Show>
  </div>;
}
