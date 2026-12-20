// Confirmations and name prompts opened from sidebar menus.
import { state } from "@/core/store";
import { Icon } from "@/ui/Icon";
import { Button, Dialog, TextField } from "@/ui/primitives";
import { createSignal, For, Match, Show, Switch } from "solid-js";
import { snoozeError, tomorrowMorning } from "@/core/attention-model";
import {
  normalizeThreadGroupName,
  THREAD_GROUP_COLORS,
  THREAD_GROUP_ICONS,
} from "@/core/thread-groups";
import { closeSnoozeDialog, snoozeDialog, submitSnoozeDialog } from "./attention";
import { deleteChat, removeProject, renameProject } from "./actions";
import { deviceName, listedThreadGroups, spaceName } from "./model";
import { dialog, setDialog, type SidebarDialog, titleOf } from "./overlay";
import { changeSection, changeThreadGroup, sections, threadGroupFor, threadGroups } from "./pins";
import { now, singleLine, uuid } from "./util";

const close = () => setDialog(null);

function opened<K extends SidebarDialog["kind"]>(kind: K) {
  const current = dialog();
  return current?.kind === kind ? (current as Extract<SidebarDialog, { kind: K }>) : null;
}

function NamePrompt(props: { title: string; label: string; placeholder: string; initial: string; submit: string; onSubmit: (name: string) => boolean | void; allowEmpty?: boolean }) {
  const [value, setValue] = createSignal(() => props.initial);
  const submit = (event: Event) => {
    event.preventDefault();
    const name = value().trim();
    if (!name && !props.allowEmpty) return;
    if (props.onSubmit(name) !== false) close();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={props.title}
      footer={
        <>
          <Button variant="ghost" onClick={close}>Cancel</Button>
          <Button variant="primary" type="submit" form="sb-name-form" disabled={!value().trim() && !props.allowEmpty}>{props.submit}</Button>
        </>
      }
    >
      <form id="sb-name-form" class="sb-dialog-field" onSubmit={submit}>
        <TextField aria-label={props.label} placeholder={props.placeholder} value={value()} onInput={(e) => setValue(e.currentTarget.value)} autofocus />
      </form>
    </Dialog>
  );
}

function Confirm(props: { title: string; body: string; action: string; onConfirm: () => void }) {
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={props.title}
      description={props.body}
      footer={
        <>
          <Button variant="ghost" onClick={close}>Cancel</Button>
          <Button
            variant="danger"
            onClick={() => {
              props.onConfirm();
              close();
            }}
          >
            {props.action}
          </Button>
        </>
      }
    />
  );
}

export function Dialogs() {
  return (
    <>
    <SnoozeDialog />
    <Switch>
      <Match when={opened("deleteChat")}>
        {(d) => {
          const chat = state.chats[d().chatId];
          const title = singleLine(chat ? titleOf(chat) : "") || "New session";
          return <Confirm title="Delete session?" body={`“${title}” will be permanently deleted. This can’t be undone.`} action="Delete" onConfirm={() => deleteChat(d().chatId)} />;
        }}
      </Match>
      <Match when={opened("removeProject")}>
        {(d) => {
          const space = state.spaces[d().spaceId];
          const name = space ? spaceName(space) : "this project";
          const device = (space && deviceName(space.deviceId)) || "its device";
          const count = Object.values(state.chats).filter((chat) => chat.spaceId === d().spaceId).length;
          const body = `Removing “${name}” permanently deletes its ${count} ${count === 1 ? "session" : "sessions"} on ${device}. This can’t be undone.`;
          return <Confirm title="Remove project?" body={body} action="Remove" onConfirm={() => removeProject(d().spaceId)} />;
        }}
      </Match>
      <Match when={opened("renameProject")}>
        {(d) => {
          const space = state.spaces[d().spaceId];
          return (
            <NamePrompt
              title="Rename project"
              label="Project name"
              placeholder={space ? spaceName({ ...space, name: null }) : "Project name"}
              initial={space?.name?.trim() || (space ? spaceName(space) : "")}
              submit="Rename"
              allowEmpty
              onSubmit={(name) => renameProject(d().spaceId, name)}
            />
          );
        }}
      </Match>
      <Match when={opened("section")}>
        {(d) => {
          const existing = d().sectionId ? sections().find((s) => s.id === d().sectionId) : undefined;
          return (
            <NamePrompt
              title={existing ? "Edit section" : "New section"}
              label="Section name"
              placeholder="Section name"
              initial={existing?.name ?? ""}
              submit={existing ? "Save" : "Create section"}
              onSubmit={(name) => {
                if (existing) {
                  if (name !== existing.name) changeSection({ action: "rename", id: existing.id, name });
                  return;
                }
                const id = uuid();
                changeSection({ action: "create", id, name });
                const assign = d().assign;
                if (assign) changeSection({ action: "assign", sessionId: assign, sectionId: id });
              }}
            />
          );
        }}
      </Match>
      <Match when={opened("addToGroup")}>
        {(d) => <AddToGroupDialog sessionId={d().sessionId} />}
      </Match>
      <Match when={opened("editGroup")}>
        {(d) => <EditGroupDialog groupId={d().groupId} />}
      </Match>
    </Switch>
    </>
  );
}

function AddToGroupDialog(props: { sessionId: string }) {
  const [name, setName] = createSignal("");
  const current = () => threadGroupFor(props.sessionId);
  const available = () => listedThreadGroups(now()).filter((g) => g.id !== current()?.id);
  const normalized = () => normalizeThreadGroupName(name());
  const matching = () => {
    const n = normalized()?.toLowerCase();
    return n ? available().find((g) => g.name.toLowerCase() === n) : undefined;
  };
  const submit = (event: Event) => {
    event.preventDefault();
    const n = normalized();
    if (!n) return;
    const existing = matching();
    if (existing) {
      changeThreadGroup({ action: "assign", sessionId: props.sessionId, groupId: existing.id });
    } else {
      changeThreadGroup({ action: "create", id: `grp-${uuid()}`, name: n, sessionIds: [props.sessionId] });
    }
    close();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title={current() ? "Move to group" : "Add to group"}
      footer={
        <>
          <Button variant="ghost" onClick={close}>Cancel</Button>
          <Button variant="primary" type="submit" form="sb-group-add-form" disabled={!normalized()}>
            {matching() ? "Join group" : "Create group"}
          </Button>
        </>
      }
    >
      <form id="sb-group-add-form" class="sb-dialog-field" onSubmit={submit}>
        <TextField
          aria-label="Group name"
          placeholder="Group name"
          value={name()}
          maxlength={80}
          onInput={(e) => setName(e.currentTarget.value)}
          autofocus
        />
      </form>
      <Show when={available().length > 0}>
        <div class="sb-tgroup-list">
          <For each={available()}>
            {(group) => (
              <button
                type="button"
                class="sb-tgroup-pick"
                data-tg-color={group.color ?? undefined}
                onClick={() => {
                  changeThreadGroup({ action: "assign", sessionId: props.sessionId, groupId: group.id });
                  close();
                }}
              >
                <Show when={group.icon}>
                  {(iconName) => <span class="sb-tgroup-icon"><Icon name={iconName()} size={14} /></span>}
                </Show>
                <span class="sb-tgroup-pick-name">{group.name}</span>
                <span class="sb-count">{group.sessionIds.length}</span>
              </button>
            )}
          </For>
        </div>
      </Show>
    </Dialog>
  );
}

function EditGroupDialog(props: { groupId: string }) {
  const group = () => threadGroups().find((g) => g.id === props.groupId);
  const [name, setName] = createSignal(group()?.name ?? "");
  const [icon, setIcon] = createSignal<string | null>(group()?.icon ?? null);
  const [color, setColor] = createSignal<string | null>(group()?.color ?? null);
  const normalized = () => normalizeThreadGroupName(name());
  const submit = (event: Event) => {
    event.preventDefault();
    const n = normalized();
    if (!n) return;
    changeThreadGroup({ action: "update", id: props.groupId, name: n, icon: icon(), color: color() });
    close();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && close()}
      title="Edit group"
      description="Change the group’s name, icon, and color."
      footer={
        <>
          <Button variant="ghost" onClick={close}>Cancel</Button>
          <Button variant="primary" type="submit" form="sb-group-edit-form" disabled={!normalized()}>
            Save
          </Button>
        </>
      }
    >
      <form id="sb-group-edit-form" class="sb-dialog-field" onSubmit={submit}>
        <TextField
          aria-label="Group name"
          placeholder="Group name"
          value={name()}
          maxlength={80}
          onInput={(e) => setName(e.currentTarget.value)}
          autofocus
        />
        <div class="sb-tgroup-colors" role="radiogroup" aria-label="Group color">
          <button
            type="button"
            class="sb-tgroup-swatch sb-tgroup-swatch-none"
            data-selected={color() === null ? "true" : undefined}
            title="No color"
            onClick={() => setColor(null)}
          >
            <Icon name="close" size={10} />
          </button>
          <For each={THREAD_GROUP_COLORS}>
            {(c) => (
              <button
                type="button"
                class="sb-tgroup-swatch"
                data-tg-color={c}
                data-selected={color() === c ? "true" : undefined}
                title={c}
                onClick={() => setColor(c)}
              />
            )}
          </For>
        </div>
        <div class="sb-tgroup-icons" role="radiogroup" aria-label="Group icon" data-tg-color={color() ?? undefined}>
          <button
            type="button"
            class="sb-tgroup-icon-btn"
            data-selected={icon() === null ? "true" : undefined}
            title="No icon"
            onClick={() => setIcon(null)}
          >
            <Icon name="close" size={12} />
          </button>
          <For each={THREAD_GROUP_ICONS}>
            {(ic) => (
              <button
                type="button"
                class="sb-tgroup-icon-btn"
                data-selected={icon() === ic ? "true" : undefined}
                title={ic}
                onClick={() => setIcon(ic)}
              >
                <Icon name={ic} size={15} />
              </button>
            )}
          </For>
        </div>
      </form>
    </Dialog>
  );
}

/** Local `YYYY-MM-DDTHH:mm` for a datetime-local input. */
function localInput(date: Date) {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** Custom "Snooze until…": a local date and time, stored as a UTC deadline. */
function SnoozeDialog() {
  return <Show when={snoozeDialog() !== null}><SnoozeForm /></Show>;
}

function SnoozeForm() {
  const [value, setValue] = createSignal(localInput(new Date(tomorrowMorning())));
  const until = () => new Date(value()).getTime();
  const error = () => (value() ? snoozeError(until(), Date.now()) : "Choose a date and time.");
  const submit = (event: Event) => {
    event.preventDefault();
    if (error()) return;
    // A dialog opened before a reconnect or account switch never writes.
    submitSnoozeDialog(until());
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => !open && closeSnoozeDialog()}
      title="Snooze until"
      description="It leaves the sidebar and stays quiet until then. Work keeps running."
      footer={
        <>
          <Button variant="ghost" onClick={closeSnoozeDialog}>Cancel</Button>
          <Button variant="primary" type="submit" form="sb-snooze-form" disabled={!!error()}>Snooze</Button>
        </>
      }
    >
      <form id="sb-snooze-form" class="sb-dialog-field" onSubmit={submit}>
        <TextField type="datetime-local" aria-label="Snooze until" value={value()} min={localInput(new Date())} onInput={(e) => setValue(e.currentTarget.value)} autofocus />
        <Show when={value() && error()}>{(message) => <p class="sb-dialog-error" role="alert">{message()}</p>}</Show>
      </form>
    </Dialog>
  );
}
