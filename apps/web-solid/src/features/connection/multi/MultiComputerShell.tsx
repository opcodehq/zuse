import { FilterMenu } from "@/features/sidebar/ProjectFilter";
import { Seam } from "@/shell/Seam";
import { ActivityRowContent } from "@/features/sidebar/ActivityRowContent";
import { SidebarNav, SidebarTitle } from "@/features/sidebar/SidebarChrome";
import { Footer } from "@/features/sidebar/Footer";
import { setSidebarVisible, setView, sidebarVisible, view } from "@/core/view";
import "@/features/sidebar/sidebar.css";
import { ActivityRowActions } from "@/features/sidebar/ActivityRowActions";
import { option, setOption, shelfCollapsed, toggleShelf } from "@/features/sidebar/prefs";
import { EntriesMenu } from "@/features/sidebar/menus";
import { ProjectAvatar, DiffStat, StatusMark } from "@/features/sidebar/Row";
import { harnessIcon, harnessTint, now, timeAgo } from "@/features/sidebar/util";
import { openCloudWorkspace } from "../cloud";
import { SHELVES, SHELF_LABEL } from "@/core/activity-model";
import type { JSX } from "@solidjs/web";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { Icon } from "@/ui/Icon";
import { toast, dismissToast, ToastRegion } from "@/ui/primitives";
import { describeLink, forget } from "../computers";
import { registerComputerAdder, type AddRequest } from "./navigation";
import { dispatchComputerAction, registerGlobalKeys, type ComputerAction, type GlobalKey } from "./bridge";
import { active, activateComputer, addRecipe, applyComputerSnapshot, computers, FRAME_PARAM, inComputerFrame, multiMode, nextThread, primaryRecipe, activityThreads, activityProjects, compareActivityThreads, recipeKey, removeRecipe, stagePairing, type Recipe, type ThreadTarget } from "./model";
import "./multi.css";

export function MultiComputerShell(props: { children: JSX.Element }) {
  return <Show when={!inComputerFrame()} fallback={props.children}><ComputerHost>{props.children}</ComputerHost></Show>;
}
function ComputerHost(props: { children: JSX.Element }) {
  const frames = new Map<string, HTMLIFrameElement>();
  const ready = new Set<string>();
  const pending = new Map<string, ComputerAction[]>();
  const [query, setQuery] = createSignal("");
  const [searchOpen, setSearchOpen] = createSignal(false);
  const filter = () => option("activityProjectFilter");
  const setFilter = (value: string | null) => setOption("activityProjectFilter", value);
  const [settledLimit, setSettledLimit] = createSignal(10);
  const [dragged, setDragged] = createSignal<ThreadTarget | null>(null);
  const rowKey = (computer: string, id: string) => JSON.stringify([computer, id]);
  const [drawer, setDrawer] = createSignal(false);
  const width = () => Math.min(300, Math.max(200, view.preferences.sidebarWidth));
  const resize = (value: number) => setView(draft => { draft.preferences.sidebarWidth = Math.min(300, Math.max(200, value)); });
  let search: HTMLInputElement | undefined;
  const selected = (computer: string, chat: string) => active() === computer && computers().find(value => value.id === computer)?.snapshot?.selected === chat;
  const rows = createMemo(() => {
    const pins = option("activityPinnedOrder");
    return activityThreads(computers(), query(), filter()).map(row => !option("showWorking") && row.shelf === "working" ? { ...row, shelf: "active" as const } : row).sort((a, b) => {
      if (a.shelf === "pinned" && b.shelf === "pinned") {
        const ai = pins.indexOf(rowKey(a.computer, a.id)), bi = pins.indexOf(rowKey(b.computer, b.id));
        if (ai >= 0 || bi >= 0) return (ai < 0 ? pins.length : ai) - (bi < 0 ? pins.length : bi);
      }
      return compareActivityThreads(a, b);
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
  const latestUndo = () => [...computers()].sort((a, b) => (b.snapshot?.undoToken ?? 0) - (a.snapshot?.undoToken ?? 0))[0];
  createEffect(() => computers().map(computer => ({ id: computer.id, token: computer.snapshot?.undoToken ?? 0 })), values => {
    const token = Math.max(0, ...values.map(value => value.token));
    for (const value of values) frames.get(value.id)?.contentWindow?.postMessage({ type: "zuse.computer.undo-window", frame: value.id, token }, location.origin);
  });
  // A computer frame opens the Undo window but shows no toast. This toast owns the window: closing it ends the Undo.
  let remoteUndoToast: number | undefined;
  let remoteUndoValue = "";
  createEffect(() => {
    const latest = latestUndo();
    return latest ? `${latest.id}\n${latest.snapshot?.undoToken ?? 0}` : "";
  }, value => {
    // Every snapshot re-runs this effect. Only a new Undo window may replace the toast, or its countdown would restart and its close would end the window.
    if (value === remoteUndoValue) return;
    remoteUndoValue = value;
    if (remoteUndoToast !== undefined) dismissToast(remoteUndoToast);
    remoteUndoToast = undefined;
    const [id, text] = value.split("\n");
    const token = Number(text);
    if (!id || id === "primary" || !(token > 0)) return;
    const closed = () => frames.get(id)?.contentWindow?.postMessage({ type: "zuse.computer.undo-close", frame: id, token }, location.origin);
    remoteUndoToast = toast("Thread updated", "default", { label: "Undo", run: () => send(id, { kind: "undo", token }) }, 5000, closed);
  });
  onCleanup(() => { if (remoteUndoToast !== undefined) dismissToast(remoteUndoToast); });
  const pick = (target: ThreadTarget) => {
    const row = rows().find(row => row.computer === target.computer && row.id === target.chat);
    if (row?.source.kind === "launch") send(row.computer, { kind: "cloudLaunch" });
    else if (row?.source.kind === "cloud") {
      try { openCloudWorkspace({ workspaceId: row.source.workspaceId, ...row.source.owner }); }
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
      const latest = latestUndo();
      const token = latest?.snapshot?.undoToken ?? 0;
      if (latest && token > 0) send(latest.id, { kind: "undo", token });
      return;
    }
    if (key.kind === "search") { setSidebarVisible(true); setSearchOpen(true); setDrawer(true); queueMicrotask(() => search?.focus()); return; }
    if (key.kind === "sidebar") {
      if (window.matchMedia("(max-width: 800px)").matches) { setSidebarVisible(true); setDrawer(!drawer()); }
      else { setSidebarVisible(!sidebarVisible()); setDrawer(false); }
      return;
    }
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
  return <div class="mc-shell" data-multi={multiMode() ? "true" : undefined} data-drawer={drawer() ? "true" : undefined} data-sidebar-hidden={!sidebarVisible() ? "true" : undefined}>
    <Show when={multiMode()}>
      <button class="mc-mobile-open" aria-label="Show projects panel" onClick={() => { setSidebarVisible(true); setDrawer(!drawer()); }}><Icon name="monitor" size={18} /></button>
      <aside class="sb mc-sidebar" style={{ width: `${width()}px` }} aria-label="Projects across computers" onKeyDown={event => {
        if (event.key === "Escape") { setDrawer(false); search?.blur(); }
        else if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); globalKey({ kind: "cycle", forward: event.key === "ArrowDown" }); }
      }}>
        <SidebarTitle onToggle={() => { setSidebarVisible(false); setDrawer(false); }} />
        <SidebarNav onNewThread={() => send(active(), { kind: "new" })} onNewProject={() => send(active(), { kind: "newProject" })} onNavigate={route => send("primary", { kind: "navigate", route })} onConnect={() => send("primary", { kind: "settings", section: "devices" })} />
        <div class="sb-heading mc-activity-heading"><span class="sb-heading-label">Activity</span>
          <button class="sb-hbtn" aria-label="Search across computers" onClick={() => { setSearchOpen(!searchOpen()); if (!searchOpen()) setQuery(""); else queueMicrotask(() => search?.focus()); }}><Icon name="magnifer" size={14} /></button>
          <FilterMenu projects={() => activityProjects(computers()).map(project => ({ ...project, spaceId: project.key }))} value={filter} onSelect={setFilter} onNewProject={() => send(active(), { kind: "newProject" })} placement="bottom-end" trigger={attrs => <button {...attrs} class="sb-hbtn" aria-label="Filter by project"><Icon name="folder" size={14} /></button>} />
          <EntriesMenu label="Activity options" entries={() => [{ kind: "item", label: "Working section", checked: option("showWorking"), keepOpen: true, onSelect: () => setOption("showWorking", !option("showWorking")) }]} trigger={attrs => <button {...attrs} class="sb-hbtn" aria-label="Activity options"><Icon name="more-horizontal" size={14} /></button>} />
          <button class="sb-hbtn" aria-label="New thread" onClick={() => send(active(), { kind: "new" })}><Icon name="plus" size={14} /></button>
        </div>
        <Show when={searchOpen()}><div class="sb-search"><Icon name="magnifer" size={12} /><input ref={search} class="mc-search" aria-label="Search across computers" placeholder="Search title, project, branch" value={query()} onInput={event => setQuery(event.currentTarget.value)} /></div></Show>
        <Show when={filter()}><div class="mc-project-filter sb-chiprow"><div class="sb-chip"><FilterMenu projects={() => activityProjects(computers()).map(project => ({ ...project, spaceId: project.key }))} value={filter} onSelect={setFilter} onNewProject={() => send(active(), { kind: "newProject" })} placement="bottom-start" trigger={attrs => <button {...attrs} class="sb-chip-open" aria-label="Change project filter">{activityProjects(computers()).find(project => project.key === filter())?.name ?? "Unavailable project"}</button>} /><button class="sb-chip-x" aria-label="Clear project filter" onClick={() => setFilter(null)}><Icon name="close" size={12} /></button></div></div></Show>
        <div class="sb-scroll mc-projects mc-activity"><For each={SHELVES}>{shelf => {
          const members = () => rows().filter(row => row.shelf === shelf);
          const collapsible = shelf === "working" || shelf === "snoozed" || shelf === "settled";
          return <Show when={shelf === "active" || shelf === "settled" || members().length > 0 || (shelf === "pinned" && !!dragged())}>
            <section class="mc-shelf" data-shelf={shelf} data-dragging={dragged() ? "true" : undefined} onDragOver={event => dragOver(event, shelf)} onDrop={event => drop(event, shelf)}>
              <Show when={collapsible || dragged()}><Show when={collapsible} fallback={<div class="sb-head mc-shelf-heading">{SHELF_LABEL[shelf]}</div>}>
                <button class="sb-head mc-shelf-heading" aria-expanded={shelfCollapsed(shelf) ? "false" : "true"} onClick={() => toggleShelf(shelf)}><span class="sb-head-label">{SHELF_LABEL[shelf]}</span><span class="sb-count">{members().length}</span><span class="mc-shelf-spacer" /><Icon name={shelfCollapsed(shelf) ? "alt-arrow-right" : "alt-arrow-down"} size={12} /></button>
              </Show></Show>
              <For each={members().filter(visible)}>{row => <div class="sb-row sb-activity-row mc-activity-row" data-selected={selected(row.computer, row.id) ? "true" : undefined} data-two-line={shelf !== "snoozed" && shelf !== "settled" ? "true" : undefined} data-shelf={shelf} data-unread={row.status === "completed" ? "true" : undefined} data-compact={shelf === "snoozed" || shelf === "settled" ? "true" : undefined} draggable={row.connected && row.source.kind !== "launch" ? "true" : "false"} onDragStart={event => { if (event.dataTransfer) { event.dataTransfer.setData("text/plain", rowKey(row.computer, row.id)); event.dataTransfer.effectAllowed = "move"; } requestAnimationFrame(() => setDragged({ computer: row.computer, chat: row.id })); }} onDragEnd={() => setDragged(null)} onDragOver={event => dragOver(event, shelf)} onDrop={event => drop(event, shelf, row)}>
                <ActivityRowContent title={<span class="mc-thread-title">{row.title}</span>} pinned={shelf === "pinned"}
                  button={{ class: "mc-thread", "aria-current": selected(row.computer, row.id) ? "page" : undefined, "data-computer": row.computer, "data-chat": row.id, title: computers().find(computer => computer.id === row.computer)?.label, onClick: () => pick({ computer: row.computer, chat: row.id }) }}
                  metadata={<><ProjectAvatar name={row.project} remotes={row.remotes} /><span class="sb-activity-project">{row.project}</span><Show when={row.branch}><span class="sb-activity-branch">{row.branch}</span></Show><span class="sb-activity-marks"><Show when={row.metadata?.pullRequest}>{pr => <span title={pr().state}>#{pr().number}</span>}</Show><Show when={row.metadata?.provider}>{provider => <span title={provider()} style={{ color: harnessTint(provider()) ?? undefined }}><Icon name={harnessIcon(provider())} size={12} /></span>}</Show><Show when={row.metadata?.additions || row.metadata?.deletions}><DiffStat additions={row.metadata?.additions ?? 0} deletions={row.metadata?.deletions ?? 0} /></Show><Icon name={row.source.kind !== "chat" ? "dither-cloud" : row.computer === "primary" ? "dither-monitor" : "remote-server"} size={12} /><Show when={!row.connected}><span>Offline</span></Show></span></>}
                  age={row.until ? new Date(row.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) : row.at ? timeAgo(row.at, now()) : ""} ageTitle={row.until ? `Snoozed until ${new Date(row.until).toLocaleString()}` : undefined}
                  status={row.status !== "idle" ? <StatusMark chatId="" status={row.status} /> : undefined}
                  actions={row.source.kind !== "launch" ? <div class="mc-row-actions"><ActivityRowActions quiet={shelf === "settled" || shelf === "snoozed"}
                  onAttention={request => send(row.computer, { kind: "attention", chat: row.id, request })}
                  onCustomSnooze={() => send(row.computer, { kind: "snoozeDialog", chat: row.id })}
                  more={<EntriesMenu label="More actions" entries={() => [
                    { kind: "item", label: shelf === "pinned" ? "Unpin" : "Pin", icon: "pin", onSelect: () => send(row.computer, { kind: "pin", chat: row.id, pinned: shelf !== "pinned" }) },
                    { kind: "item", label: "Archive", icon: "archive-minimalistic", onSelect: () => send(row.computer, { kind: "archive", chat: row.id, archived: true }) },
                  ]} trigger={attrs => <button {...attrs} type="button" aria-label="More actions"><Icon name="more-horizontal" size={13} /></button>} />}
                /></div> : undefined}
                />
              </div>}</For>
              <Show when={shelf === "settled" && !shelfCollapsed(shelf) && members().length > settledLimit()}><button class="mc-show-more" onClick={() => setSettledLimit(value => value + 25)}>Show more</button></Show>
              <Show when={shelf === "active" && !members().length}><div class="mc-empty">{query() || filter() ? "No matching threads" : "Nothing needs you right now"}</div></Show>
            </section>
          </Show>;
        }}</For></div>
        <Footer settingsOpen={active() === "primary" && view.route.kind === "settings"} onSettings={() => send("primary", active() === "primary" && view.route.kind === "settings" ? { kind: "navigate", route: "chat" } : { kind: "settings" })} onGit={() => send(active(), { kind: "git" })} gitOpen={computers().find(computer => computer.id === active())?.snapshot?.gitOpen ?? false} gitEnabled={!!computers().find(computer => computer.id === active())?.snapshot?.selected} working={activityThreads(computers()).filter(row => row.status === "working").length} />
      </aside>
      <Show when={sidebarVisible()}><Seam label="Resize sidebar" value={width()} style={{ left: `${width() - 10}px`, top: "38px" }} onDrag={resize} onKey={delta => resize(width() + delta)} onReset={() => resize(232)} /></Show>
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
