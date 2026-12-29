// Menu contents for rows, project headings, sections and view options. Kobalte's menu parts are
// shared by dropdown and context menus, so one renderer serves both.
import { state } from "@/core/store";
import { isQuiet, type AttentionTarget } from "@/core/attention-model";
import {
  attentionSupported, changeAttention, chatTarget, openSnoozeDialog, policyFor, quietTarget, tomorrowMorning,
} from "./attention";
import { navigate } from "@/core/view";
import { exportChat } from "@/features/export";
import { Icon } from "@/ui/Icon";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { type JSX } from "@solidjs/web";
import { For, Match, Show, Switch, untrack } from "solid-js";
import { forkChat, openProjectArchive, setArchived } from "./actions";
import { projectKey } from "./model";
import { isArchived, setDialog, setRenaming, setSearchOpen } from "./overlay";
import { changeSection, changeThreadGroup, pinnedIds, sections, setPinned, threadGroupFor, threadGroups } from "./pins";
import { option, organization, setOption, setOrganization, setSidebarLayout, sidebarLayout } from "./prefs";
import { newThreadInGroup, pinThreadGroup, settleThreadGroup, snoozeThreadGroup, wakeThreadGroup } from "./thread-group-actions";
import type { Shelf } from "@/core/activity-model";
import { copyText, now } from "./util";

export type Entry =
  | { kind: "item"; label: string; icon?: string; danger?: boolean; disabled?: boolean; checked?: boolean; /** Show `checked` as a switch instead of a check mark. */ toggle?: boolean; keepOpen?: boolean; onSelect: () => void }
  | { kind: "sub"; label: string; icon?: string; /** The current choice, shown before the arrow. */ value?: string; entries: () => Entry[] }
  | { kind: "custom"; label: string; icon?: string; meta?: string; /** `meta` couldn't be brought up to date. */ metaOld?: boolean; visible?: boolean; content: () => JSX.Element }
  | { kind: "separator" }
  | { kind: "heading"; label: string };

export function MenuEntries(props: { entries: Entry[] }) {
  return (
    <For each={props.entries}>
      {(entry) => (
        <Switch>
          <Match when={entry.kind === "separator"}>
            <DropdownMenu.Separator class="menu-sep sb-sep" />
          </Match>
          <Match when={entry.kind === "heading" && entry}>
            {(heading) => <div class="menu-label">{heading().label}</div>}
          </Match>
          <Match when={entry.kind === "item" && entry.checked === undefined && entry}>
            {(item) => (
              <DropdownMenu.Item
                class="menu-item"
                data-danger={item().danger ? "true" : undefined}
                disabled={item().disabled}
                closeOnSelect={!item().keepOpen}
                onSelect={() => item().onSelect()}
              >
                <Show when={item().icon}>{(name) => <Icon name={name()} size={14} />}</Show>
                <span>{item().label}</span>
              </DropdownMenu.Item>
            )}
          </Match>
          <Match when={entry.kind === "item" && entry.checked !== undefined && entry}>
            {(item) => (
              <DropdownMenu.CheckboxItem
                class="menu-item"
                data-current={item().checked && !item().toggle && !item().keepOpen ? "true" : undefined}
                checked={!!item().checked}
                disabled={item().disabled}
                closeOnSelect={!item().keepOpen}
                onChange={() => item().onSelect()}
              >
                <Show when={item().icon}>{(name) => <Icon name={name()} size={14} />}</Show>
                <span>{item().label}</span>
                <Show when={!item().toggle} fallback={<span class="toggle sb-menu-toggle" aria-hidden="true" data-on={item().checked ? "true" : undefined} />}>
                  <DropdownMenu.ItemIndicator class="sb-menu-check">
                    <Icon name="check" size={14} />
                  </DropdownMenu.ItemIndicator>
                </Show>
              </DropdownMenu.CheckboxItem>
            )}
          </Match>
          <Match when={entry.kind === "sub" && entry}>
            {(sub) => (
              <DropdownMenu.Sub overlap gutter={4}>
                <DropdownMenu.SubTrigger class="menu-item">
                  <Show when={sub().icon}>{(name) => <Icon name={name()} size={14} />}</Show>
                  <span>{sub().label}</span>
                  <Show when={sub().value}>{(value) => <span class="sb-menu-value">{value()}</span>}</Show>
                  <span class="sb-menu-sub"><Icon name="alt-arrow-right" size={14} /></span>
                </DropdownMenu.SubTrigger>
                <DropdownMenu.Portal>
                  <DropdownMenu.SubContent class="menu">
                    <MenuEntries entries={untrack(sub().entries)} />
                  </DropdownMenu.SubContent>
                </DropdownMenu.Portal>
              </DropdownMenu.Sub>
            )}
          </Match>
          <Match when={entry.kind === "custom" && entry.visible !== false && entry}>
            {(custom) => (
              <DropdownMenu.Sub overlap gutter={4}>
                <DropdownMenu.SubTrigger class="menu-item">
                  <Show when={custom().icon}>{(name) => <Icon name={name()} size={14} />}</Show>
                  <span style={{ flex: 1, "min-width": 0 }}>{custom().label}</span>
                  <Show when={custom().meta}>{(meta) => <span class="sb-usage-meta" style={{ opacity: custom().metaOld ? 0.6 : undefined }}>{meta()}</span>}</Show>
                  <span class="sb-menu-sub"><Icon name="alt-arrow-right" size={14} /></span>
                </DropdownMenu.SubTrigger>
                <DropdownMenu.Portal>
                  <DropdownMenu.SubContent class="menu sb-detail">{custom().content()}</DropdownMenu.SubContent>
                </DropdownMenu.Portal>
              </DropdownMenu.Sub>
            )}
          </Match>
        </Switch>
      )}
    </For>
  );
}

/** A dropdown on any trigger element, filled with entries. */
export function EntriesMenu(props: {
  label: string;
  entries: () => Entry[];
  trigger: (triggerProps: Record<string, unknown>) => JSX.Element;
  placement?: "bottom-start" | "bottom-end" | "top-start" | "top-end" | "right-start";
  onOpenChange?: (open: boolean) => void;
  class?: string;
}) {
  return (
    <DropdownMenu placement={props.placement ?? "bottom-end"} gutter={4} modal={false} onOpenChange={(open) => props.onOpenChange?.(open)}>
      <DropdownMenu.Trigger as={(triggerProps: Record<string, unknown>) => props.trigger(triggerProps)} aria-label={props.label} />
      <DropdownMenu.Portal>
        <DropdownMenu.Content class={`menu ${props.class ?? ""}`} aria-label={props.label}>
          <MenuEntries entries={untrack(props.entries)} />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

// ---- attention (crates/ui shell/attention.rs render_attention_menu_rows) ----

/**
 * Reopen (when quiet), Snooze presets and Settle for a thread, captain or cloud workspace.
 * `reopen` is the target Reopen clears when it differs from the one Snooze and Settle act on
 * (a worker silenced by its captain); by default it is `target` itself, when that is quiet.
 */
export function attentionEntries(target: AttentionTarget, reopen: AttentionTarget | null = isQuiet(policyFor(target), now()) ? target : null): Entry[] {
  if (!attentionSupported()) return [];
  return [
    ...(reopen ? [{ kind: "item", label: "Reopen", icon: "arrow-up-right", onSelect: () => void changeAttention(reopen, { mode: "active" }) } as Entry] : []),
    {
      kind: "sub",
      label: "Snooze",
      icon: "clock-circle",
      entries: () => [
        { kind: "item", label: "1 hour", onSelect: () => void changeAttention(target, { mode: "snoozed", until: new Date(Date.now() + 3_600_000).toISOString() }) },
        { kind: "item", label: "Tomorrow at 9 AM", onSelect: () => void changeAttention(target, { mode: "snoozed", until: tomorrowMorning() }) },
        { kind: "item", label: "Custom date and time…", onSelect: () => openSnoozeDialog(target) },
      ],
    },
    { kind: "item", label: "Settle", icon: "check-circle", onSelect: () => void changeAttention(target, { mode: "settled" }) },
  ];
}

// ---- chat rows (crates/ui shell.rs render_overlays, chat menu) ----

export function chatEntries(chatId: string): Entry[] {
  const chat = state.chats[chatId];
  if (!chat) return [];
  const archived = isArchived(chat);
  const pinned = pinnedIds().includes(chatId);
  const all = sections();
  const current = all.find((s) => s.sessionIds.includes(chatId));
  const entries: Entry[] = [{ kind: "item", label: "Rename", icon: "pen", onSelect: () => setRenaming(chatId) }];
  if (!archived) {
    const target = chatTarget(chatId);
    // Reopen clears whatever silences the thread (as reopenChat does), even its captain's policy.
    if (target) entries.push(...attentionEntries(target, quietTarget(chatId)));
  }
  if (!archived) {
    entries.push({ kind: "item", label: pinned ? "Unpin" : "Pin", icon: "pin", onSelect: () => setPinned(chatId, !pinned) });
    if (sidebarLayout() === "activity") {
      const currentGroup = threadGroupFor(chatId);
      entries.push({
        kind: "item",
        label: currentGroup ? "Move to group…" : "Add to group…",
        icon: "folder-tree",
        onSelect: () => setDialog({ kind: "addToGroup", sessionId: chatId }),
      });
      if (currentGroup) {
        entries.push({
          kind: "item",
          label: "Remove from group",
          icon: "close",
          onSelect: () => changeThreadGroup({ action: "assign", sessionId: chatId, groupId: null }),
        });
      }
    } else {
      entries.push({
        kind: "sub",
        label: "Move to section",
        icon: "list",
        entries: () => [
          ...all.map(
            (section): Entry => ({
              kind: "item",
              label: section.name,
              checked: section.id === current?.id,
              onSelect: () => changeSection({ action: "assign", sessionId: chatId, sectionId: section.id }),
            }),
          ),
          ...(all.length ? [{ kind: "separator" } as Entry] : []),
          { kind: "item", label: "New section…", icon: "plus", onSelect: () => setDialog({ kind: "section", sectionId: null, assign: chatId }) },
          ...(current
            ? [{ kind: "item", label: "Remove from section", icon: "close", onSelect: () => changeSection({ action: "assign", sessionId: chatId, sectionId: null }) } as Entry]
            : []),
        ],
      });
    }
    entries.push({ kind: "item", label: "Fork to new thread", icon: "fork", onSelect: () => void forkChat(chatId) });
  }
  entries.push({
    kind: "item",
    label: archived ? "Unarchive" : "Archive",
    icon: archived ? "archive-up-minimalistic" : "archive-minimalistic",
    onSelect: () => setArchived(chatId, !archived),
  });
  const sessionId = typeof chat.harnessSessionId === "string" && chat.harnessSessionId.trim() ? chat.harnessSessionId : null;
  entries.push({
    kind: "sub",
    label: "Copy",
    icon: "copy",
    entries: () => [
      ...(chat.cwd ? [{ kind: "item", label: "Path", icon: "copy", onSelect: () => void copyText(chat.cwd!, "Path") } as Entry] : []),
      { kind: "item", label: "Chat ID", icon: "copy", onSelect: () => void copyText(chat.id, "Chat ID") },
      ...(sessionId ? [{ kind: "item", label: "Harness session ID", icon: "copy", onSelect: () => void copyText(sessionId, "Harness session ID") } as Entry] : []),
    ],
  });
  entries.push({
    kind: "sub",
    label: "Export",
    icon: "arrow-down",
    entries: () => [
      { kind: "item", label: "Markdown", onSelect: () => void exportChat(chatId, "markdown") },
      { kind: "item", label: "JSON", onSelect: () => void exportChat(chatId, "json") },
      { kind: "item", label: "HTML", onSelect: () => void exportChat(chatId, "html") },
      { kind: "item", label: "PDF (brief)", onSelect: () => void exportChat(chatId, "pdf") },
      { kind: "item", label: "PDF (detailed)", onSelect: () => void exportChat(chatId, "pdf-detailed") },
      { kind: "separator" },
      { kind: "item", label: "Zip with attachments", onSelect: () => void exportChat(chatId, "zip") },
    ],
  });
  entries.push({ kind: "separator" });
  entries.push({ kind: "item", label: "Delete…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => setDialog({ kind: "deleteChat", chatId }) });
  return entries;
}

// ---- project headings (shell/spaces.rs render_space_overlays) ----

export function projectEntries(spaceId: string): Entry[] {
  const space = state.spaces[spaceId];
  if (!space) return [];
  return [
    { kind: "item", label: "Rename…", icon: "pen", onSelect: () => setDialog({ kind: "renameProject", spaceId }) },
    { kind: "item", label: "Archived chats", icon: "archive-minimalistic", onSelect: () => openProjectArchive(projectKey(space)) },
    { kind: "item", label: "Usage", icon: "dashboard-speed", onSelect: () => navigate({ kind: "usage" }) },
    { kind: "item", label: "Remove…", icon: "trash-bin-minimalistic", danger: true, onSelect: () => setDialog({ kind: "removeProject", spaceId }) },
  ];
}

// ---- custom sections (shell/sidebar_sections.rs) ----

export function threadGroupEntries(shelf: Shelf, groupId: string): Entry[] {
  const group = threadGroups().find((g) => g.id === groupId);
  if (!group) return [];
  const pinned = shelf === "pinned";
  const settled = shelf === "settled";
  const snoozed = shelf === "snoozed";
  const pinnable = !settled && !snoozed;
  const entries: Entry[] = [
    { kind: "item", label: "New thread in group", icon: "pen-new-square", onSelect: () => newThreadInGroup(groupId) },
    { kind: "separator" },
  ];
  if (pinnable) {
    entries.push({ kind: "item", label: pinned ? "Unpin group" : "Pin group", icon: "pin", onSelect: () => pinThreadGroup(shelf, groupId) });
  }
  entries.push({
    kind: "item",
    label: settled ? "Reopen group" : "Settle group",
    icon: settled ? "arrow-up-right" : "check-circle",
    onSelect: () => settleThreadGroup(shelf, groupId),
  });
  if (snoozed) {
    entries.push({ kind: "item", label: "Wake group", icon: "clock-circle", onSelect: () => wakeThreadGroup(groupId) });
  } else {
    entries.push({
      kind: "sub",
      label: "Snooze group",
      icon: "clock-circle",
      entries: () => [
        { kind: "item", label: "1 hour", onSelect: () => snoozeThreadGroup(shelf, groupId, new Date(Date.now() + 3_600_000).toISOString()) },
        { kind: "item", label: "Tomorrow at 9 AM", onSelect: () => snoozeThreadGroup(shelf, groupId, tomorrowMorning()) },
      ],
    });
  }
  entries.push(
    { kind: "separator" },
    { kind: "item", label: "Edit group…", icon: "pen", onSelect: () => setDialog({ kind: "editGroup", groupId }) },
    { kind: "item", label: "Ungroup threads", icon: "close", danger: true, onSelect: () => changeThreadGroup({ action: "dissolve", id: groupId }) },
  );
  return entries;
}

export function sectionEntries(sectionId: string): Entry[] {
  const section = sections().find((s) => s.id === sectionId);
  if (!section) return [];
  const live = section.sessionIds.filter((id) => {
    const chat = state.chats[id];
    return chat && !isArchived(chat);
  });
  return [
    { kind: "item", label: "Edit section", icon: "pen", onSelect: () => setDialog({ kind: "section", sectionId }) },
    { kind: "item", label: "Archive all", icon: "archive-minimalistic", disabled: !live.length, onSelect: () => live.forEach((id) => setArchived(id, true)) },
    { kind: "item", label: "Delete", icon: "trash-bin-minimalistic", danger: true, onSelect: () => changeSection({ action: "delete", id: sectionId }) },
  ];
}

// ---- view options (shell/spaces.rs render_sidebar_view_menu) ----

export function viewEntries(): Entry[] {
  // Getters keep rows mounted while toggles that leave the menu open change.
  const toggle = (label: string, icon: string, key: "showWorking" | "showBranch" | "showHarness" | "showProjectIcon" | "showLocation" | "showProjectFilter"): Entry => ({
    kind: "item",
    label,
    icon,
    get checked() {
      return option(key);
    },
    keepOpen: true,
    onSelect: () => setOption(key, !option(key)),
  });
  const layout: Entry[] = [
    // Device-local; switching keeps the Standard view's organization, pins and sections.
    { kind: "heading", label: "Sidebar" },
    { kind: "item", label: "Standard", icon: "folder-tree", get checked() { return sidebarLayout() === "standard"; }, onSelect: () => setSidebarLayout("standard") },
    { kind: "item", label: "Activity", icon: "checklist", get checked() { return sidebarLayout() === "activity"; }, onSelect: () => setSidebarLayout("activity") },
  ];
  const search: Entry = { kind: "item", label: "Search threads", icon: "magnifer", onSelect: () => setTimeout(() => setSearchOpen(true)) };
  if (sidebarLayout() === "activity") return [...layout, { kind: "separator" }, toggle("Working section", "terminal", "showWorking"), { kind: "separator" }, search];
  return [
    { kind: "heading", label: "View" },
    { kind: "item", label: "Projects", icon: "folder", get checked() { return organization() === "projects"; }, onSelect: () => setOrganization("projects") },
    { kind: "item", label: "Threads", icon: "list", get checked() { return organization() === "threads"; }, onSelect: () => setOrganization("threads") },
    { kind: "separator" },
    ...layout,
    { kind: "separator" },
    {
      kind: "sub",
      label: "Sort",
      get value() { return option("sort") === "created" ? "Created" : "Last updated"; },
      entries: () => [
        { kind: "item", label: "Last updated", icon: "clock-circle", get checked() { return option("sort") === "updated"; }, onSelect: () => setOption("sort", "updated") },
        { kind: "item", label: "Created", icon: "calendar", get checked() { return option("sort") === "created"; }, onSelect: () => setOption("sort", "created") },
      ],
    },
    {
      kind: "sub",
      label: "Show",
      entries: () => [
        toggle("Branch", "git-branch", "showBranch"),
        toggle("Harness", "bot", "showHarness"),
        toggle("Project icon", "project-default", "showProjectIcon"),
        toggle("Location", "remote-server", "showLocation"),
        toggle("Project filter", "folder", "showProjectFilter"),
      ],
    },
    { kind: "separator" },
    {
      kind: "item",
      label: "Group by device",
      toggle: true,
      get checked() {
        return organization() === "devices";
      },
      // Leaving Threads swaps Compact for Density, which an open menu cannot do.
      keepOpen: organization() !== "threads",
      onSelect: () => (organization() === "devices" ? setOption("byDevice", false) : setOrganization("devices")),
    },
    organization() === "threads"
      ? { kind: "item", label: "Compact", toggle: true, get checked() { return option("compact"); }, keepOpen: true, onSelect: () => setOption("compact", !option("compact")) }
      : {
          kind: "sub",
          label: "Density",
          get value() { return option("density") === "compact" ? "Compact" : "Detailed"; },
          entries: () => [
            { kind: "item", label: "Compact", icon: "list", get checked() { return option("density") === "compact"; }, onSelect: () => setOption("density", "compact") },
            { kind: "item", label: "Detailed", icon: "checklist", get checked() { return option("density") === "detailed"; }, onSelect: () => setOption("density", "detailed") },
          ],
        },
    { kind: "separator" },
    search,
    { kind: "item", label: "Create Section", icon: "plus", onSelect: () => setDialog({ kind: "section", sectionId: null }) },
  ];
}
