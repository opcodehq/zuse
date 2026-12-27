import { ActivityRowContent } from "./ActivityRowContent";
import { registerRowTip, type RowTipInfo } from "./RowHover";
import { ActivityRowActions } from "./ActivityRowActions";
import { EntriesMenu } from "./menus";
import { attentionSupported, changeAttention, chatTarget, openSnoozeDialog, snoozeDialog } from "./attention";
import { linkedPrCounts, ownedPullRequests, workspace } from "@/features/workspace/store";
import { compactDeadline } from "@/core/attention-model";
import { archiveWorkspace } from "@/features/plugins-cloud/cloud/state";
// One session row (crates/ui shell.rs render_chat_row, sidebar branch): one line under a project
// heading, or the two-line card with avatar, title, age, location and diff size.
import type { Chat } from "@/core/protocol";
import { chatAttentionState, quietLabel } from "./attention";
import { state } from "@/core/store";
import { createAvatar } from "@/core/avatar";
import { narrowLayout, navigate, view } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { agentIcon, agentTint } from "@/ui/harness";
import { TerminalSpinner } from "@/ui/loaders";
import { ContextMenu } from "@kobalte/core/context-menu";
import { Dynamic, type JSX } from "@solidjs/web";
import { createMemo, createSignal, Match, onSettled, Show, Switch, untrack } from "solid-js";
import { renameChat, selectChat, setArchived } from "./actions";
import { diffFor } from "./diffs";
import { endDrag, startDrag } from "./drag";
import { chatEntries, MenuEntries } from "./menus";
import { avatarSpace, awaitingKind, branchOf, deviceName, harnessOf, isRemote, locationLabel, projectRemotes, spaceName, type Indicator, type Item, type RowItem } from "./model";
import { dialog, dragging, isArchived, renaming, setRenaming, titleOf } from "./overlay";
import { option } from "./prefs";
import { compactCount, githubAvatarAccount, harnessTint, initials, now, singleLine, time, timeAgo } from "./util";

const LABELS: Record<Indicator, string | null> = { working: "Working", awaitingInput: "Input", errored: "Failed", completed: "Done", idle: null };

const statusColor = (status: Indicator) =>
  status === "working"
    ? "color-mix(in srgb, var(--accent) 55%, transparent)"
    : status === "awaitingInput"
      ? "color-mix(in srgb, var(--accent) 60%, transparent)"
      : status === "errored"
        ? "color-mix(in srgb, var(--danger) 65%, transparent)"
        : status === "completed"
          ? "color-mix(in srgb, var(--success) 90%, transparent)"
          : "var(--text-faint)";

/** The attention mark: each reason its own shape; routine states have none. */
function attentionGlyph(chatId: string, status: Indicator): { icon: string; color: string } | null {
  if (status === "errored") return { icon: "status-failed", color: "color-mix(in srgb, var(--danger) 80%, transparent)" };
  if (status !== "awaitingInput") return null;
  const kind = awaitingKind(chatId);
  if (kind === "plan") return { icon: "status-plan", color: "var(--success)" };
  if (kind === "permission") return { icon: "status-permission", color: "var(--warning)" };
  return { icon: "status-question", color: "var(--warning)" };
}

export function StatusMark(props: { chatId: string; status: Indicator; size?: number }) {
  const glyph = () => attentionGlyph(props.chatId, props.status);
  return (
    <span class="sb-status" role="img" aria-label={LABELS[props.status] ?? "Idle"}>
      <Switch>
        <Match when={props.status === "working"}>
          <TerminalSpinner size={13} decorative />
        </Match>
        <Match when={props.status === "completed"}>
          <span style={{ color: statusColor("completed"), display: "inline-flex" }}>
            <Icon name="check" size={11} />
          </span>
        </Match>
        <Match when={glyph()}>
          {(g) => (
            <span style={{ color: g().color, display: "inline-flex" }}>
              <Icon name={g().icon} size={props.size ?? 13} />
            </span>
          )}
        </Match>
      </Switch>
    </span>
  );
}

export function DiffStat(props: { additions: number; deletions: number }) {
  return (
    <span class="sb-diff" aria-label={`${props.additions} lines added, ${props.deletions} removed`}>
      <Show when={props.additions > 0}>
        <span class="add">+{compactCount(props.additions)}</span>
      </Show>
      <Show when={props.deletions > 0}>
        <span class="del">−{compactCount(props.deletions)}</span>
      </Show>
    </span>
  );
}

/** Repository artwork: the GitHub owner's avatar over a monogram tile. */
export function ProjectAvatar(props: { name: string; remotes: (string | null | undefined)[]; title?: string }) {
  const [failed, setFailed] = createSignal<string | null>(null);
  const url = createAvatar(() => githubAvatarAccount(props.remotes));
  return (
    <span class="sb-avatar" title={props.title} aria-hidden="true">
      <span class="sb-mono">{initials(props.name)}</span>
      <Show when={url() && failed() !== url() && url()}>
        {(src) => <img src={src()} alt="" loading="lazy" referrerpolicy="no-referrer" onError={() => setFailed(src())} />}
      </Show>
    </span>
  );
}

function focusRenameField(input: HTMLInputElement) {
  input.focus({ preventScroll: true });
  input.select();
}

function RenameField(props: { chat: Chat; menuOpen: boolean }) {
  let input!: HTMLInputElement;
  let done = false;
  /** Enter and Escape give focus back to the row. */
  const finish = (commit: boolean, refocus = false) => {
    if (done) return;
    done = true;
    const id = props.chat.id;
    if (commit) renameChat(id, input.value);
    setRenaming(null);
    if (refocus)
      requestAnimationFrame(() => document.querySelector<HTMLElement>(`.sb-row[data-chat-id="${CSS.escape(id)}"] .sb-row-open`)?.focus({ preventScroll: true }));
  };
  onSettled(() => {
    let outsidePress = false;
    const outside = (event: Event) => {
      if (!narrowLayout()) return;
      if (event.type === "pointerdown") outsidePress = !event.composedPath().includes(input);
      // Ignore the menu item's click that opened this field.
      if (!outsidePress) return;
      // Keep focus until click, then cancel and consume the complete tap.
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.type === "click") finish(false, true);
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("click", outside, true);
    // Keep focus in the open menu. Its close handler will focus this field.
    if (!props.menuOpen) focusRenameField(input);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("click", outside, true);
    };
  });
  return (
    <form class="sb-rename-form" onSubmit={(event) => {
      event.preventDefault();
      event.stopPropagation();
      finish(true, true);
    }}>
      <input
        ref={input}
        class="sb-rename"
        name="title"
        enterkeyhint="done"
        aria-label="Session title"
        value={titleOf(props.chat)}
        onPointerDown={(event) => {
          // Clear the selection before Android handles the tap and places the caret.
          if (event.pointerType === "touch" && input.selectionStart !== input.selectionEnd) {
            const end = input.selectionEnd ?? input.value.length;
            input.setSelectionRange(end, end);
          }
        }}
        onClick={(e) => e.stopPropagation()}
        onDblClick={(e) => e.stopPropagation()}
        onKeyDown={(e) => {
          // Row and list keys (F2, arrows, Home/End) are the field's own while editing; app shortcuts still work.
          if (!(e.ctrlKey || e.metaKey) || ["ArrowUp", "ArrowDown", "Home", "End"].includes(e.key)) e.stopPropagation();
          if (e.key === "Escape" && !e.isComposing) {
            e.preventDefault();
            finish(false, true);
          }
        }}
        onBlur={() => { if (!narrowLayout()) finish(true); }}
      />
    </form>
  );
}

export function Row(props: { item: RowItem; search: boolean }) {
  const chat = () => state.chats[props.item.chatId];
  return <Show when={chat()}>{(c) => <RowBody chat={c()} item={props.item} search={props.search} />}</Show>;
}

function RowBody(props: { chat: Chat; item: RowItem; search: boolean }) {
  const id = () => props.chat.id;
  // Search lists quiet threads labelled; their real status still shows.
  const quiet = () => (props.search || props.item.showQuiet ? quietLabel(props.chat.id) : null);
  const compactQuiet = () => {
    const attention = chatAttentionState(id());
    if (props.search || props.item.shelf !== "snoozed" || attention.mode !== "snoozed") return quiet();
    return compactDeadline(attention.until, now());
  };
  const fullQuiet = () => {
    const attention = chatAttentionState(id());
    return props.item.shelf === "snoozed" && attention.mode === "snoozed"
      ? `Snoozed until ${new Date(attention.until).toLocaleString()}` : quiet();
  };
  const status = () => props.item.indicator;
  const archived = () => isArchived(props.chat);
  const selected = createMemo(() => {
    if (view.route.kind !== "chat" || !view.selectedChatId) return false;
    const open = state.chats[view.selectedChatId];
    return (open?.threadId ?? view.selectedChatId) === id();
  });
  const twoLine = () => props.item.twoLine;
  const nested = () => props.item.nested;
  const name = () => singleLine(titleOf(props.chat)) || "New session";
  // Accessible name keeps the quiet state; the visible title truncates on its own.
  const title = () => [name(), fullQuiet()].filter(Boolean).join(" · ");
  const label = () => LABELS[status()];
  const working = () => status() === "working";
  const unseenDone = () => status() === "completed";
  const space = () => avatarSpace(props.chat);
  const showAvatar = () => !nested() && option("showProjectIcon") && !!space();
  const harness = () => (option("showHarness") ? harnessOf(props.chat) : null);
  const diff = () => diffFor(props.chat);
  const pullRequest = () => ownedPullRequests(id())[0] ?? workspace.changeRequests[id()]?.changeRequest;
  const avatarBadge = () => !nested() && working() && showAvatar();
  const attentionBadge = () => twoLine() && !working() && !unseenDone() && !!label() && showAvatar();
  const age = () => {
    const at = time(props.chat.lastMessageAt) || time(props.chat.createdAt);
    return timeAgo(at, now());
  };
  const statusMark = () => !!label() && !unseenDone();
  const leadsTitle = () => !nested() && statusMark() && !avatarBadge() && !attentionBadge();
  const branch = () => (option("showBranch") ? branchOf(props.chat) : "");
  // Hover card: the full title, then what the truncated row cannot show. The list shows it (RowHover).
  const tip = (): RowTipInfo => {
    const s = space();
    const request = pullRequest();
    const at = time(props.chat.lastMessageAt) || time(props.chat.createdAt);
    const lines = [
      [label() === "Input" ? "Needs input" : label(), fullQuiet()].filter(Boolean).join(" · "),
      `${s ? spaceName(s) : "No project"} · ${deviceName(props.chat.deviceId) ?? "Unknown device"}`,
      branchOf(props.chat) && `Branch ${branchOf(props.chat)}`,
      [harnessOf(props.chat), props.chat.config?.model].filter(Boolean).join(" · "),
      request && `#${request.number} ${request.state} pull request`,
      at && `Active ${new Date(at).toLocaleString()}`,
    ];
    return { title: name(), lines: lines.filter((line): line is string => !!line) };
  };
  registerRowTip(untrack(id), tip);
  let row!: HTMLDivElement;
  // Where focus goes when the menu closes: the control that opened it, the row button for the keyboard keys.
  let restoreFocus: HTMLElement | null = null;
  let interactedOutside = false;
  const [menuOpen, setMenuOpen] = createSignal(false);
  const restoreMenuFocus = () => {
    const opener = restoreFocus ?? row.querySelector<HTMLElement>(".sb-row-open");
    restoreFocus = null;
    const field = renaming() === id() ? row.querySelector<HTMLInputElement>(".sb-rename") : null;
    if (field) focusRenameField(field);
    else if (opener && (!interactedOutside || narrowLayout()) && !dialog() && !snoozeDialog()) opener.focus({ preventScroll: true });
  };
  const openMenu = (opener: HTMLElement | null = row.querySelector<HTMLElement>(".sb-row-open")) => {
    restoreFocus = opener;
    const rect = row.getBoundingClientRect();
    row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: rect.left + 24, clientY: rect.bottom - 4 }));
  };

  const avatar = (): JSX.Element => (
    <Show
      when={showAvatar() && space()}
      fallback={
        <Show when={!nested() && harness()}>
          {(h) => (
            <span class="sb-avatar" style={{ display: "flex", "align-items": "center", "justify-content": "center", color: harnessTint(h()) ?? "color-mix(in srgb, var(--text-muted) 80%, transparent)" }}>
              <Icon name={agentIcon(h(), props.chat.config?.model)} size={14} />
            </span>
          )}
        </Show>
      }
    >
      {(s) => (
        <span class="sb-avatar-wrap">
          <ProjectAvatar name={spaceName(s())} remotes={projectRemotes(s())} />
          <Show when={avatarBadge()}>
            <span class="sb-badge" role="img" aria-label="Working"><TerminalSpinner size={10} decorative /></span>
          </Show>
          <Show when={attentionBadge()}>
            <span class="sb-badge">
              <StatusMark chatId={id()} status={status()} size={10} />
            </span>
          </Show>
        </span>
      )}
    </Show>
  );

  // Touch layouts get a modal menu: a tap outside closes it, which also makes the actions button a toggle, and the list
  // cannot scroll out from under the point the menu is anchored to. Desktop keeps the page live around it.
  // A tall menu (zoomed in, short window) keeps a strip of page around it, so the tap-outside close stays reachable.
  return (
    <ContextMenu modal={narrowLayout()} overflowPadding={narrowLayout() ? 48 : undefined} onOpenChange={(open) => {
      setMenuOpen(open);
      if (open) interactedOutside = false;
      // Kobalte calls onCloseAutoFocus only for modal menus.
      else if (!narrowLayout()) restoreMenuFocus();
    }}>
      <ContextMenu.Trigger
        as="div"
        ref={row}
        disabled={renaming() === id()}
        class={["sb-row", { "sb-activity-row": !!props.item.shelf || twoLine() }]}
        style={{ height: `${props.item.size - props.item.top}px` }}
        data-selected={selected() ? "true" : undefined}
        data-two-line={twoLine() ? "true" : undefined}
        data-shelf={props.item.shelf}
        data-unread={unseenDone() && !archived() ? "true" : undefined}
        data-archived={archived() ? "true" : undefined}
        data-dragging={dragging() === id() ? "true" : undefined}
        data-chat-id={id()}
        draggable={(!props.search && !archived() && renaming() !== id()) ? "true" : "false"}
        onDragStart={(e: DragEvent) => startDrag(e, id())}
        onDragEnd={endDrag}
      >
        <Show when={props.item.shelf || twoLine()} fallback={
          <>
            <Dynamic
              component={renaming() === id() ? "div" : "button"}
              type={renaming() === id() ? undefined : "button"}
              class="sb-row-open sb-focus"
              aria-current={selected() ? "page" : undefined}
              aria-label={`${title()}${label() ? `, ${label() === "Input" ? "needs input" : label()!.toLowerCase()}` : ""}${archived() ? ", archived" : ""}`}
              aria-keyshortcuts="F2 Shift+F10"
              onClick={() => selectChat(id())}
              onDblClick={() => !props.search && setRenaming(id())}
              onKeyDown={(e: KeyboardEvent) => {
                if (e.key === "F2") {
                  e.preventDefault();
                  setRenaming(id());
                } else if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) {
                  e.preventDefault();
                  openMenu();
                }
              }}
            >
              <Show when={nested()}>
                <span class="sb-row-lead">
                  <Show
                    when={statusMark()}
                    fallback={
                      <span class="sb-branch">
                        <Icon name="git-state-branch" size={12} />
                      </span>
                    }
                  >
                    <StatusMark chatId={id()} status={status()} />
                  </Show>
                </span>
              </Show>
              {avatar()}
              <div class="sb-row-body">
                <div class="sb-row-line">
                  <Show when={leadsTitle()}>
                    <StatusMark chatId={id()} status={status()} />
                  </Show>
                  <Show when={props.item.shelf === "pinned"}><span class="sb-pin-mark" role="img" aria-label="Pinned"><Icon name="pin" size={11} /></span></Show>
                  <Show when={renaming() === id()} fallback={<span class="sb-row-title">{name()}</span>}>
                    <RenameField chat={props.chat} menuOpen={menuOpen()} />
                  </Show>
                  {/* Search rows: quiet state stays readable however long the title is. */}
                  <Show when={renaming() !== id() && quiet()}>
                    {(state) => <span class="sb-row-quiet" aria-label={fullQuiet() ?? state()}>{compactQuiet()}</span>}
                  </Show>
                </div>
                <Show when={twoLine()}>
                  <span class="sb-row-meta">
                    <span class="sb-row-loc">
                      {locationLabel(props.chat)}
                      <Show when={branch()}>{(b) => <> · {b()}</>}</Show>
                    </span>
                    <Show when={harness()}>{provider => <span style={{ display: "inline-flex", color: agentTint(provider(), props.chat.config?.model) ?? undefined }}><Icon name={agentIcon(provider(), props.chat.config?.model)} size={11} /></span>}</Show>
                    <Show when={pullRequest()}>{pr => <span>#{pr().number}</span>}</Show>
                    <Show when={diff()}>{(d) => <DiffStat additions={d().additions} deletions={d().deletions} />}</Show>
                  </span>
                </Show>
              </div>
            </Dynamic>
            <span class="sb-row-trail">
              <Switch fallback={<span class="sb-row-time">{age()}</span>}>
                <Match when={!twoLine() && diff()}>{(d) => <DiffStat additions={d().additions} deletions={d().deletions} />}</Match>
                <Match when={twoLine() && attentionBadge() && label()}>
                  {(text) => (
                    <span class="sb-row-attn" style={{ color: status() === "awaitingInput" ? "var(--warning)" : statusColor(status()) }}>
                      {text() === "Input" ? "Needs input" : text()}
                    </span>
                  )}
                </Match>
              </Switch>
              <button
                type="button"
                class="sb-row-more"
                aria-label={`Actions for ${name()}`}
                title="Session actions"
                onClick={(e) => {
                  e.stopPropagation();
                  openMenu(e.currentTarget);
                }}
              >
                <Icon name="more-horizontal" size={14} />
              </button>
              <button
                type="button"
                class="sb-row-archive"
                aria-label={archived() ? `Unarchive ${name()}` : `Archive ${name()}`}
                title={archived() ? "Unarchive session" : "Archive session"}
                onClick={(e) => {
                  e.stopPropagation();
                  setArchived(id(), !archived());
                }}
              >
                <Icon name={archived() ? "archive-up-minimalistic" : "archive-minimalistic"} size={13} />
              </button>
            </span>
          </>
        }>
          <ActivityRowContent editing={renaming() === id()} title={<><Show when={renaming() === id()} fallback={name()}><RenameField chat={props.chat} menuOpen={menuOpen()} /></Show><Show when={renaming() !== id() && quiet()}><span class="sb-row-quiet">{compactQuiet()}</span></Show></>}
            metadata={<><Show when={showAvatar() && space()}>{s => <ProjectAvatar name={spaceName(s())} remotes={projectRemotes(s())} />}</Show><span class="sb-activity-project">{nested() && !props.item.shelf ? branch() : locationLabel(props.chat)}</span><span class="sb-activity-marks"><Show when={pullRequest()}>{pr => <span>#{pr().number}</span>}</Show><Show when={diff()}>{d => <DiffStat additions={d().additions} deletions={d().deletions} />}</Show><Icon name={isRemote(props.chat) ? "remote-server" : "monitor"} size={12} /><Show when={harness()}>{h => <Icon name={agentIcon(h(), props.chat.config?.model)} size={12} />}</Show></span></>}
            age={props.item.shelf === "snoozed" ? compactQuiet() ?? age() : age()}
            status={status() !== "idle" ? <StatusMark chatId={id()} status={status()} /> : undefined} pinned={props.item.shelf === "pinned"}
            button={{ "aria-label": `${title()}${label() ? `, ${label() === "Input" ? "needs input" : label()!.toLowerCase()}` : ""}`, "aria-keyshortcuts": "F2 Shift+F10", "aria-current": selected() ? "page" : undefined, onClick: () => selectChat(id()), onDblClick: () => setRenaming(id()), onKeyDown: (e: KeyboardEvent) => { if (e.key === "F2") { e.preventDefault(); setRenaming(id()); } else if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) { e.preventDefault(); openMenu(); } } }}
            actions={props.item.shelf && !archived() && attentionSupported() ? <ActivityRowActions quiet={props.item.shelf === "snoozed" || props.item.shelf === "settled"}
              onAttention={request => { const target = chatTarget(id()); if (target) void changeAttention(target, request); }} onCustomSnooze={() => { const target = chatTarget(id()); if (target) openSnoozeDialog(target); }}
              more={<EntriesMenu label="More actions" entries={() => chatEntries(id())} trigger={attrs => <button {...attrs} type="button" aria-label="More actions"><Icon name="more-horizontal" size={13} /></button>} />} /> : <span class="sb-activity-actions">
              <button type="button" class="sb-row-archive" aria-label={archived() ? `Unarchive ${name()}` : `Archive ${name()}`} title={archived() ? "Unarchive" : "Archive"} onClick={() => setArchived(id(), !archived())}><Icon name={archived() ? "archive-up-minimalistic" : "archive-minimalistic"} size={13} /></button>
              <button type="button" class="sb-row-more" aria-label={`Actions for ${name()}`} title="More actions" onClick={event => openMenu(event.currentTarget)}><Icon name="more-horizontal" size={13} /></button>
            </span>}
          />
        </Show>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content
          class="menu"
          aria-label={`Actions for ${name()}`}
          onInteractOutside={() => { interactedOutside = true; }}
          onCloseAutoFocus={(e: Event) => {
            // The trigger is not focusable: hand focus to the rename field, or back to the control that
            // opened the menu. A dialog opened by a menu item (Delete…, Snooze…) keeps the focus it took.
            e.preventDefault();
            restoreMenuFocus();
          }}
        >
          <MenuEntries entries={untrack(() => chatEntries(id()))} />
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu>
  );
}

/** A cloud chat's row, in the same shape as a local thread's: it opens the chat's workspace in place. */
export function CloudRow(props: { item: Extract<Item, { kind: "cloudThread" }> }) {
  const diff = () => linkedPrCounts(workspace.ownedPullRequests.filter(pr => pr.workspaceId === props.item.workspaceId));
  const selected = () => view.route.kind === "cloudTask" && view.route.workspaceId === props.item.workspaceId;
  const open = () => navigate(props.item.pending ? { kind: "chat" } : { kind: "cloudTask", workspaceId: props.item.workspaceId });
  const label = () => `${props.item.title}${props.item.label ? `, ${props.item.label.toLowerCase()}` : ""}, cloud`;
  const age = () => (props.item.at ? timeAgo(props.item.at, now()) : "");
  const archive = () => <button type="button" class="sb-row-archive" aria-label={`Archive ${props.item.title}`} title="Archive session" onClick={() => archiveWorkspace(props.item.workspaceId)}><Icon name="archive-minimalistic" size={13} /></button>;
  const card = () => (
    <div class="sb-row sb-activity-row" style={{ height: `${props.item.size - props.item.top}px` }} data-two-line="true" data-selected={selected() ? "true" : undefined}>
      <ActivityRowContent title={props.item.title} age={age()} button={{ "aria-label": label(), "aria-current": selected() ? "page" : undefined, onClick: open }}
        status={props.item.label ? <span class="sb-row-time" style={{ color: props.item.indicator === "errored" ? statusColor("errored") : undefined }}>{props.item.label}</span> : props.item.indicator !== "idle" ? <StatusMark chatId={props.item.workspaceId} status={props.item.indicator} /> : undefined}
        metadata={<>
          <Show when={!props.item.nested && option("showProjectIcon")}><ProjectAvatar name={props.item.project} remotes={[props.item.repository]} /></Show>
          <span class="sb-activity-project">{props.item.nested ? (option("showBranch") ? props.item.branch : "") : props.item.project}</span>
          <span class="sb-activity-marks">
            <Show when={diff()}>{d => <DiffStat additions={d().additions} deletions={d().deletions} />}</Show>
            <Icon name="cloud" size={12} />
            <Show when={option("showHarness") && props.item.provider}><Icon name={agentIcon(props.item.provider)} size={12} /></Show>
          </span>
        </>}
        actions={props.item.pending ? undefined : <span class="sb-activity-actions">{archive()}</span>} />
    </div>
  );
  return (
    <Show when={!props.item.twoLine} fallback={card()}>
    <div class="sb-row" style={{ height: `${props.item.size - props.item.top}px` }} data-selected={selected() ? "true" : undefined}>
      <button
        type="button"
        class="sb-row-open sb-focus"
        aria-current={selected() ? "page" : undefined}
        aria-label={label()}
        // A chat still being created has no workspace yet; its notice and Retry sit above the composer.
        onClick={open}
      >
        <Show when={props.item.nested}>
          <span class="sb-row-lead">
            <Show when={props.item.indicator !== "idle"} fallback={<span class="sb-branch" title="Cloud"><Icon name="cloud" size={12} /></span>}>
              <StatusMark chatId={props.item.workspaceId} status={props.item.indicator} />
            </Show>
          </span>
        </Show>
        <span class="sb-row-body">
          <span class="sb-row-line">
            <Show when={!props.item.nested && props.item.indicator !== "idle"}><StatusMark chatId={props.item.workspaceId} status={props.item.indicator} /></Show>
            <span class="sb-row-title">{props.item.title}</span>
          </span>
        </span>
      </button>
      <span class="sb-row-trail">
        <Show when={diff()}>{d => <DiffStat additions={d().additions} deletions={d().deletions} />}</Show>
        <Show when={props.item.label}>{label => <span class="sb-row-time" style={{ color: props.item.indicator === "errored" ? statusColor("errored") : undefined }}>{label()}</span>}</Show>
        <Show when={!props.item.label && !diff() && props.item.at}>{at => <span class="sb-row-time">{timeAgo(at(), now())}</span>}</Show>
        <Show when={!props.item.pending}>
          {archive()}
        </Show>
      </span>
    </div>
    </Show>
  );
}
