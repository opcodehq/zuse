// One automation: what starts it, what the agent does, and where it runs
// (crates/ui/src/shell/automations/editor.rs).
import { ModelPicker } from "@/features/settings/ModelPicker";
import { Select, Switch as Toggle, type Option } from "@/features/settings/widgets";
import { state } from "@/core/store";
import { internsEnabled } from "@/core/experiments";
import { triggerDetail } from "@/features/interns/automations-model";
import { Icon } from "@/ui/Icon";
import { Button, IconButton, Menu, Tooltip } from "@/ui/primitives";
import { Dialog as KDialog } from "@kobalte/core/dialog";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, createStore, For, Match, Show, snapshot, Switch, untrack } from "solid-js";
import { addTrigger, DAYS, FAMILIES, formErrors, GITHUB_EVENTS, ISSUE_EVENTS, scheduleOf, SCHEDULES, setSchedule, SLACK_EVENTS, splitList, TRIGGER_ICONS, TRIGGER_LABELS, type Automation, type AutomationConfig, type IssueTrigger, type Notification, type Schedule, type Trigger, type TriggerKind } from "./model";
import { automations, change, failure, saveAutomation } from "./store";

const ADD: TriggerKind[] = ["github", "schedule", "slack", "linear", "jira", "webhook", "security_scan", "snapshot_build", "manual"];
const ACTIONS: Option<string>[] = [
  { value: "new_session", label: "Start new session" }, { value: "reuse", label: "Continue one session" }, { value: "existing_session", label: "Message existing session" },
  { value: "zapper", label: "Send to Intern" }, { value: "auto_triage", label: "Auto-triage" }, { value: "code_scan", label: "Code scan" },
];
const PERMISSIONS: Option<string>[] = [{ value: "workspace-write", label: "Workspace edits" }, { value: "auto", label: "Auto" }, { value: "danger-full-access", label: "Full access" }];
const WINDOWS: Option<string>[] = [{ value: "60", label: "minute" }, { value: "3600", label: "hour" }, { value: "86400", label: "day" }];

function Field(props: { label: string; error?: string; children: JSX.Element }) {
  return <label class="am-field"><span>{props.label}</span>{props.children}<Show when={props.error}><em>{props.error}</em></Show></label>;
}
/** A comma-separated list. The text stays as typed while the list follows it. */
function ListField(props: { label: string; placeholder: string; values: string[]; onChange: (values: string[]) => void }) {
  const text = untrack(() => props.values.join(", "));
  return <Field label={props.label}><input class="st-field" value={text} placeholder={props.placeholder} spellcheck="false" onInput={event => props.onChange(splitList(event.currentTarget.value))} /></Field>;
}
function Events(props: { options: { value: string; label: string }[]; values: string[]; onChange: (values: string[]) => void }) {
  const chosen = () => props.options.filter(option => props.values.includes(option.value));
  const toggle = (value: string, on: boolean) => props.onChange(props.options.map(option => option.value).filter(id => (id === value ? on : props.values.includes(id))));
  return (
    <div class="am-field">
      <span>Events</span>
      <DropdownMenu gutter={4} modal={false} placement="bottom-start">
        <DropdownMenu.Trigger class="st-select" aria-label="Events"><span class="st-select-value">{chosen().map(option => option.label).join(", ") || "Choose events"}</span><span class="st-select-icon"><Icon name="alt-arrow-down" size={14} /></span></DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content class="menu">
            <For each={props.options}>
              {option => (
                <DropdownMenu.CheckboxItem class="menu-item" closeOnSelect={false} checked={props.values.includes(option.value)} onChange={on => toggle(option.value, on)}>
                  <span class="am-check"><DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator></span>{option.label}
                </DropdownMenu.CheckboxItem>
              )}
            </For>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>
    </div>
  );
}

type ScheduleTrigger = Extract<Trigger, { _tag: "schedule" }>;
function ScheduleFields(props: { trigger: ScheduleTrigger; onChange: (change: (trigger: ScheduleTrigger) => void) => void }) {
  const form = () => scheduleOf(props.trigger);
  // Someone who picked Custom keeps the cron field even while the cron matches a preset.
  const [custom, setCustom] = createSignal(false);
  const kind = () => (custom() ? "custom" : form().kind);
  const pick = (next: Schedule) => { setCustom(next === "custom"); props.onChange(trigger => setSchedule(trigger, next)); };
  const two = (value: number) => String(value).padStart(2, "0");
  const setTime = (text: string) => { const [hour, minute] = text.split(":").map(Number); if (text) props.onChange(trigger => setSchedule(trigger, kind(), { hour, minute })); };
  const local = (iso: string) => { const at = new Date(iso); return new Date(at.getTime() - at.getTimezoneOffset() * 60_000).toISOString().slice(0, 16); };
  return (
    <div class="am-thirds">
      <div class="am-field"><span>Frequency</span><Select label="Frequency" value={kind()} options={SCHEDULES} onChange={pick} /></div>
      <Show when={kind() === "weekly"}><div class="am-field"><span>Day</span><Select label="Day" value={String(form().day)} options={DAYS.map((label, day) => ({ value: String(day), label }))} onChange={day => props.onChange(trigger => setSchedule(trigger, "weekly", { day: Number(day) }))} /></div></Show>
      <Show when={kind() === "hourly"}><Field label="Minute past the hour"><input class="st-field" type="number" min="0" max="59" value={form().minute} onInput={event => { const minute = Number(event.currentTarget.value); if (Number.isInteger(minute) && minute >= 0 && minute < 60) props.onChange(trigger => setSchedule(trigger, "hourly", { minute })); }} /></Field></Show>
      <Show when={kind() === "daily" || kind() === "weekly"}><Field label="Time"><input class="st-field" type="time" value={`${two(form().hour)}:${two(form().minute)}`} onChange={event => setTime(event.currentTarget.value)} /></Field></Show>
      <Show when={kind() === "once"}><Field label="Date and time"><input class="st-field" type="datetime-local" value={props.trigger.onceAt ? local(props.trigger.onceAt) : ""} onChange={event => { const at = new Date(event.currentTarget.value); if (!Number.isNaN(at.getTime())) props.onChange(trigger => { trigger.onceAt = at.toISOString(); }); }} /></Field></Show>
      <Show when={kind() === "custom"}><Field label="Cron expression"><input class="st-field" data-mono="true" value={props.trigger.cron} placeholder="min hour day month weekday" onInput={event => { const cron = event.currentTarget.value; props.onChange(trigger => { trigger.cron = cron; }); }} /></Field></Show>
      <Show when={kind() !== "once"}><Field label="Timezone"><input class="st-field" value={props.trigger.timezone} onInput={event => { const timezone = event.currentTarget.value.trim(); props.onChange(trigger => { trigger.timezone = timezone; }); }} /></Field></Show>
    </div>
  );
}

/** A switch with its explanation kept in a tooltip. */
function SwitchRow(props: { label: string; note?: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <div class="am-switch">
      <Show when={props.note} fallback={<span>{props.label}</span>}>{note => <Tooltip content={note()}><span>{props.label}</span></Tooltip>}</Show>
      <Toggle label={props.label} description={props.note} checked={props.checked} onChange={props.onChange} />
    </div>
  );
}

/** When a Linear or Jira issue starts a run, and what the run writes back on it. */
function IssueFields(props: { trigger: IssueTrigger; onChange: (change: (trigger: IssueTrigger) => void) => void }) {
  const jira = () => props.trigger._tag === "jira";
  const status = (key: "startStatus" | "reviewStatus", label: string) => {
    const text = untrack(() => props.trigger[key] ?? "");
    return <Field label={label}><input class="st-field" value={text} placeholder="No change" onInput={event => { const value = event.currentTarget.value.trim(); props.onChange(trigger => { if (value) trigger[key] = value; else delete trigger[key]; }); }} /></Field>;
  };
  return (
    <>
      <div class="am-fields">
        <Events options={ISSUE_EVENTS} values={props.trigger.events} onChange={events => props.onChange(trigger => { trigger.events = events; })} />
        <ListField label={jira() ? "Project keys" : "Team keys"} placeholder={jira() ? "All projects" : "All teams"} values={props.trigger.projects} onChange={projects => props.onChange(trigger => { trigger.projects = projects; })} />
      </div>
      <Show when={props.trigger.events.includes("labeled") || props.trigger.events.includes("status")}>
        <div class="am-fields">
          <Show when={props.trigger.events.includes("labeled")}><ListField label="Labels" placeholder="bug, agent" values={props.trigger.labels} onChange={labels => props.onChange(trigger => { trigger.labels = labels; })} /></Show>
          <Show when={props.trigger.events.includes("status")}><ListField label="Statuses" placeholder="To Do" values={props.trigger.statuses} onChange={statuses => props.onChange(trigger => { trigger.statuses = statuses; })} /></Show>
        </div>
      </Show>
      <div class="am-fields">
        {status("startStatus", "Status when work starts")}
        {status("reviewStatus", "Status when a pull request opens")}
      </div>
      <SwitchRow label="Comment on the issue" note="Says when work starts and links the pull request." checked={props.trigger.comment !== false} onChange={comment => props.onChange(trigger => { trigger.comment = comment; })} />
    </>
  );
}

function TriggerFields(props: { trigger: Trigger; onChange: (change: (trigger: never) => void) => void }) {
  // Changes run on the draft of the same trigger, so its kind is the one shown.
  const edit = <T extends Trigger>(change: (trigger: T) => void) => props.onChange(change as unknown as (trigger: never) => void);
  const as = <K extends TriggerKind>(...kinds: K[]) => ((kinds as TriggerKind[]).includes(props.trigger._tag) ? props.trigger as Extract<Trigger, { _tag: K }> : undefined);
  return (
    <Switch>
      <Match when={as("schedule")}>{trigger => <ScheduleFields trigger={trigger()} onChange={edit} />}</Match>
      <Match when={as("linear", "jira") as IssueTrigger | undefined}>{trigger => <IssueFields trigger={trigger()} onChange={edit} />}</Match>
      <Match when={as("github")}>
        {trigger => (
          <div class="am-fields">
            <Events options={GITHUB_EVENTS} values={trigger().events} onChange={events => edit<Extract<Trigger, { _tag: "github" }>>(t => { t.events = events; })} />
            <ListField label="Repositories" placeholder="All repositories" values={trigger().repositories} onChange={values => edit<Extract<Trigger, { _tag: "github" }>>(t => { t.repositories = values; })} />
            <ListField label="Actions" placeholder="All actions" values={trigger().actions ?? []} onChange={values => edit<Extract<Trigger, { _tag: "github" }>>(t => { t.actions = values; })} />
          </div>
        )}
      </Match>
      <Match when={as("slack")}>
        {trigger => (
          <><div class="am-fields">
            <Events options={SLACK_EVENTS} values={trigger().events} onChange={events => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.events = events; })} />
            <ListField label="Channel IDs" placeholder="All channels" values={trigger().channelIds} onChange={values => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.channelIds = values; })} />
            <ListField label="Keywords" placeholder="Any message" values={trigger().keywords ?? []} onChange={values => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.keywords = values; })} />
          </div>
          <SwitchRow label="Include other bots’ messages" note="Messages from Zuse itself are always ignored to prevent loops." checked={!!trigger().includeBotMessages} onChange={on => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.includeBotMessages = on; })} /></>
        )}
      </Match>
      <Match when={as("manual")}><p class="am-note">Runs only when you start it, or from the Zuse CLI.</p></Match>
      <Match when={as("webhook", "security_scan", "snapshot_build") && automations.capabilities.environment !== "cloud"}>
        <p class="am-note">Send events with <code>zuse automation dispatch</code>. Hosted endpoints are available in cloud workspaces.</p>
      </Match>
    </Switch>
  );
}

/** The Add menu: a submenu for each kind that waits for something in particular. */
function AddTrigger(props: { onAdd: (trigger: Trigger) => void }) {
  return (
    <DropdownMenu gutter={4} modal={false} placement="bottom-end">
      <DropdownMenu.Trigger class="btn" data-variant="ghost" data-size="sm"><Icon name="plus" size={14} />Add</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class="menu am-add">
          <For each={ADD}>
            {kind => (
              <Show when={FAMILIES[kind]} fallback={<DropdownMenu.Item class="menu-item" onSelect={() => props.onAdd(addTrigger(kind))}><Icon name={TRIGGER_ICONS[kind]} size={14} />{TRIGGER_LABELS[kind]}</DropdownMenu.Item>}>
                {options => (
                  <DropdownMenu.Sub overlap gutter={4}>
                    <DropdownMenu.SubTrigger class="menu-item"><Icon name={TRIGGER_ICONS[kind]} size={14} /><span>{TRIGGER_LABELS[kind]}</span><span class="am-sub"><Icon name="alt-arrow-right" size={14} /></span></DropdownMenu.SubTrigger>
                    <DropdownMenu.Portal>
                      <DropdownMenu.SubContent class="menu">
                        <For each={options()}>{option => <DropdownMenu.Item class="menu-item" onSelect={() => props.onAdd(addTrigger(kind, option.value))}>{option.label}</DropdownMenu.Item>}</For>
                      </DropdownMenu.SubContent>
                    </DropdownMenu.Portal>
                  </DropdownMenu.Sub>
                )}
              </Show>
            )}
          </For>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  );
}

type Edit = (change: (config: AutomationConfig) => void) => void;
/** Notifications, limits and how a run executes, folded away until asked for. */
function Options(props: { config: AutomationConfig; shown: (key: string) => string | undefined; edit: Edit }) {
  const [open, setOpen] = createSignal(false);
  const wrong = () => ["rateLimit", "queue", ...(props.config.notifications ?? []).map((_, index) => `notification-${index}`)].some(key => props.shown(key));
  const expanded = () => open() || wrong();
  const add = (channel: Notification["channel"]) => props.edit(config => { (config.notifications ??= []).push({ channel, destination: "" }); });
  const windows = () => { const now = String(props.config.rateLimit.windowSeconds); return WINDOWS.some(row => row.value === now) ? WINDOWS : [...WINDOWS, { value: now, label: `${now}s` }]; };
  const count = (event: { currentTarget: HTMLInputElement }) => event.currentTarget.valueAsNumber;
  return (
    <div>
      <button type="button" class="am-more" aria-expanded={expanded() ? "true" : "false"} onClick={() => setOpen(!expanded())}>More options<Icon name={expanded() ? "alt-arrow-up" : "alt-arrow-down"} size={14} /></button>
      <Show when={expanded()}>
        <div class="am-options">
          <section>
            <h3>Notifications</h3>
            <div class="am-switch"><span>Notify when a run finishes</span>
              <Menu placement="bottom-end" trigger={trigger => <button {...trigger} type="button" class="btn" data-variant="ghost" data-size="sm"><Icon name="plus" size={14} />Add</button>}
                items={[
                  { label: automations.capabilities.emailNotifications ? "Email" : "Email isn’t set up on this server", icon: "automation-mail", disabled: !automations.capabilities.emailNotifications, onSelect: () => add("email") },
                  { label: automations.capabilities.slackNotifications ? "Slack channel" : "Slack channel, in cloud workspaces only", icon: "slack-mark", disabled: !automations.capabilities.slackNotifications, onSelect: () => add("slack") },
                ]} />
            </div>
            <For each={props.config.notifications ?? []}>
              {(row, index) => (
                <>
                  <div class="am-notify"><Icon name={row.channel === "email" ? "automation-mail" : "slack-mark"} size={14} />
                    <input class="st-field" aria-label={row.channel === "email" ? "Email address" : "Slack channel ID"} placeholder={row.channel === "email" ? "name@example.com" : "Slack channel ID"} value={row.destination} onInput={event => { const at = index(), destination = event.currentTarget.value; props.edit(config => { config.notifications![at]!.destination = destination; }); }} />
                    <IconButton icon="trash-bin-minimalistic" label="Remove notification" size="sm" onClick={() => { const at = index(); props.edit(config => { config.notifications!.splice(at, 1); }); }} />
                  </div>
                  <Show when={props.shown(`notification-${index()}`)}>{text => <p class="am-error">{text()}</p>}</Show>
                </>
              )}
            </For>
          </section>
          <section>
            <h3>Limits</h3>
            <div class="am-switch"><span>Max runs</span><div class="am-rate"><input class="st-field" type="number" min="1" aria-label="Max runs" value={props.config.rateLimit.count} onInput={event => { const value = count(event); props.edit(config => { config.rateLimit.count = value; }); }} /><span>per</span><Select label="Rate limit window" value={String(props.config.rateLimit.windowSeconds)} options={windows()} onChange={value => props.edit(config => { config.rateLimit.windowSeconds = Number(value); })} /></div></div>
            <Show when={props.shown("rateLimit")}>{text => <p class="am-error">{text()}</p>}</Show>
            <div class="am-switch"><span>Runs at once</span><div class="am-rate"><input class="st-field" type="number" min="1" aria-label="Runs at once" value={props.config.queue.maxConcurrency} onInput={event => { const value = count(event); props.edit(config => { config.queue.maxConcurrency = value; }); }} /></div></div>
            <Show when={props.shown("queue")}>{text => <p class="am-error">{text()}</p>}</Show>
            <SwitchRow label="Queue events while busy" checked={props.config.queue.enabled} onChange={on => props.edit(config => { config.queue.enabled = on; })} />
          </section>
          <section><h3>Execution</h3><p class="am-note">{props.config.cloudMachine ? "Each run starts a new cloud agent as you." : automations.capabilities.environment === "cloud" ? "Runs as you in this cloud workspace." : "Runs as you on this computer."} Network access isn’t restricted.</p></section>
        </div>
      </Show>
    </div>
  );
}

export function Editor(props: { old?: Automation; config: AutomationConfig; projects: Option<string>[]; onClose: () => void }) {
  const old = untrack(() => props.old);
  const [draft, setDraft] = createStore({ config: untrack(() => props.config) });
  const [attempted, setAttempted] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const errors = createMemo(() => formErrors(draft.config));
  const shown = (key: string) => (attempted() ? errors()[key] : undefined);
  const patch = (values: Partial<AutomationConfig>) => setDraft(state => { Object.assign(state.config, values); });
  const edit: Edit = change => setDraft(({ config }) => { change(config); });
  const action = () => (draft.config.action === "new_session" && draft.config.reuseSession ? "reuse" : draft.config.action);
  const slackOnly = () => draft.config.triggers.length > 0 && draft.config.triggers.every(trigger => trigger._tag === "slack");
  const actions = () => ACTIONS.filter(row => row.value !== "zapper" || internsEnabled() || action() === "zapper")
    .map(row => {
      const blocked = row.value === "auto_triage" && !slackOnly() ? "Slack triggers only" : draft.config.cloudMachine && !["new_session", "auto_triage"].includes(row.value) ? "Not on cloud agents" : undefined;
      return blocked && row.value !== action() ? { ...row, detail: blocked, disabled: true } : row;
    });
  const setAction = (value: string) => edit(config => {
    config.action = value === "reuse" ? "new_session" : value;
    if (value !== "existing_session") config.sessionId = null;
    if (value !== "zapper") config.internId = null;
    if (value === "existing_session" || value === "zapper") config.worktree = false;
    // One chat takes one run at a time.
    if (value === "reuse") { config.reuseSession = true; config.queue.maxConcurrency = 1; }
    else delete config.reuseSession;
  });
  const intern = () => draft.config.action === "zapper";
  const existing = () => intern() || draft.config.action === "existing_session";
  const setProject = (projectId: string) => edit(config => { config.projectId = projectId; config.sessionId = null; config.internId = null; });
  const sessions = createMemo((): Option<string>[] => Object.values(state.chats)
    .filter(chat => chat.spaceId === draft.config.projectId && chat.deviceId === state.localDeviceId && (!chat.archived || chat.id === draft.config.sessionId))
    .map(chat => ({ value: chat.id, label: chat.title || "Untitled session" })));
  const interns = createMemo((): Option<string>[] => state.interns
    .filter(row => row.status !== "archived" && row.config.homeDeviceId === state.localDeviceId && row.config.repositories.some(repo => repo.spaceId === draft.config.projectId && repo.deviceId === state.localDeviceId))
    .map(row => ({ value: row.id, label: row.config.name })));
  const computer = () => (draft.config.cloudMachine ? "Cloud agent" : state.localDeviceId ? state.devices[state.localDeviceId]?.name ?? "This computer" : "This computer");
  const save = async () => {
    setAttempted(true);
    if (Object.keys(errors()).length || saving()) return;
    setSaving(true);
    setError(null);
    try {
      await change(old?.id ?? "new", () => saveAutomation(snapshot(draft.config), old));
      props.onClose();
    } catch (problem) { setError(failure(problem)); }
    setSaving(false);
  };
  return (
    <KDialog open onOpenChange={open => { if (!open) props.onClose(); }}>
      <KDialog.Portal>
        <KDialog.Overlay class="dialog-overlay" />
        <KDialog.Content class="dialog am-editor">
          <div class="dialog-header am-head">
            <div>
              <KDialog.Title class="am-eyebrow">{old ? "Edit automation" : "New automation"}</KDialog.Title>
              <input class="am-title" aria-label="Name" value={draft.config.name} placeholder="Untitled automation" onInput={event => patch({ name: event.currentTarget.value })} />
              <input class="am-subtitle" aria-label="Description" value={draft.config.description} placeholder="Add a description" onInput={event => patch({ description: event.currentTarget.value })} />
              <Show when={shown("name")}>{text => <p class="am-error">{text()}</p>}</Show>
            </div>
            <span class="am-note">{draft.config.enabled ? "On" : "Off"}</span>
            <Toggle label="Enabled" checked={draft.config.enabled} onChange={enabled => patch({ enabled })} />
            <KDialog.CloseButton class="dialog-close" aria-label="Close dialog"><Icon name="close" size={14} /></KDialog.CloseButton>
          </div>
          <div class="am-form">
            <section>
              <div class="am-section-head">
                <h3>Triggers</h3>
                <AddTrigger onAdd={trigger => edit(config => { config.triggers.push(trigger); })} />
              </div>
              <For each={draft.config.triggers} fallback={<p class="am-card am-muted">Add a schedule, an event, or a manual trigger.</p>}>
                {(trigger, index) => (
                  <div class="am-card">
                    <div class="am-card-head"><Icon name={TRIGGER_ICONS[trigger._tag]} size={14} /><span class="am-card-title"><b>{TRIGGER_LABELS[trigger._tag]}</b> · {triggerDetail(trigger)}</span><IconButton icon="trash-bin-minimalistic" label="Remove trigger" size="sm" onClick={() => { const at = index(); setDraft(({ config }) => { config.triggers.splice(at, 1); }); }} /></div>
                    <TriggerFields trigger={trigger} onChange={change => { const at = index(); setDraft(({ config }) => { change(config.triggers[at] as never); }); }} />
                    <Show when={shown(`trigger-${index()}`)}>{text => <p class="am-error">{text()}</p>}</Show>
                  </div>
                )}
              </For>
              <Show when={shown("triggers")}>{text => <p class="am-error">{text()}</p>}</Show>
            </section>
            <Field label="Instructions" error={shown("prompt")}><textarea class="st-field am-prompt" rows={6} value={draft.config.prompt} placeholder="What should the agent do?" onInput={event => patch({ prompt: event.currentTarget.value })} /></Field>
            <section>
              <div class="am-section-head"><h3>Run settings</h3></div>
              <div class="am-grid">
                <div class="am-field"><span>Project</span><Select label="Project" value={draft.config.projectId} options={props.projects} disabled={!!old || props.projects.length < 2} onChange={setProject} /></div>
                <Show when={!intern()}><div /></Show>
                <div class="am-field"><span>Runs on</span><Select label="Runs on" value="here" options={[{ value: "here", label: computer() }]} disabled onChange={() => {}} /></div>
                <Show when={!intern()}>
                  <Show when={!existing()} fallback={<div />}>
                    <div class="am-field"><span>Run in</span>
                      <Select label="Run in" value={draft.config.worktree || draft.config.action === "auto_triage" ? "worktree" : "folder"} disabled={draft.config.action === "auto_triage"} onChange={place => patch({ worktree: place === "worktree" })}
                        options={[{ value: "folder", label: "Project folder", detail: "Works in your checkout" }, { value: "worktree", label: "New worktree", detail: draft.config.reuseSession ? "Made on the first run" : "A new one each run" }]} />
                    </div>
                  </Show>
                </Show>
                <div class="am-field"><span>Action</span><Select label="Action" value={action()} options={actions()} onChange={setAction} /></div>
                <Show when={draft.config.action === "existing_session"}><div class="am-field"><span>Session</span><Select label="Session" value={draft.config.sessionId ?? undefined} placeholder={sessions().length ? "Choose a session…" : "No sessions yet"} disabled={!sessions().length} options={sessions()} onChange={sessionId => patch({ sessionId })} /></div></Show>
                <Show when={intern()}><div class="am-field"><span>Intern</span><Select label="Intern" value={draft.config.internId ?? undefined} placeholder={interns().length ? "Choose an Intern…" : "No Interns for this project"} disabled={!interns().length} options={interns()} onChange={internId => patch({ internId })} /></div></Show>
                <Show when={!intern()}>
                  <div class="am-field"><span>Model</span><ModelPicker label="Model" disabled={existing()} harness={draft.config.agent.harness} model={draft.config.agent.model ?? null} agentDefaultLabel="Default model" onChange={(harness, model) => { if (harness) edit(config => { config.agent = { ...config.agent, harness, model, reasoning: null, modelOptions: {} }; }); }} /></div>
                  <div class="am-field"><span>Permissions</span><Select label="Permissions" value={draft.config.agent.sandbox} disabled={existing()} options={PERMISSIONS} onChange={sandbox => edit(config => { config.agent.sandbox = sandbox; })} /></div>
                </Show>
              </div>
              <Show when={intern()}><p class="am-note">Uses the Intern’s model and permissions. The run ends on delivery.</p></Show>
            </section>
            <Options config={draft.config} shown={shown} edit={edit} />
            <Show when={error()}>{text => <p class="am-error" role="alert">{text()}</p>}</Show>
          </div>
          <div class="dialog-footer"><Button onClick={props.onClose}>Cancel</Button><Button variant="primary" disabled={saving()} onClick={() => void save()}>{old ? "Save" : "Create"}</Button></div>
        </KDialog.Content>
      </KDialog.Portal>
    </KDialog>
  );
}
