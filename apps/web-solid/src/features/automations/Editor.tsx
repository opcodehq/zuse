// One automation: what starts it, what the agent does, and where it runs
// (crates/ui/src/shell/automations/editor.rs).
import { ModelPicker } from "@/features/settings/ModelPicker";
import { Select, Switch as Toggle, type Option } from "@/features/settings/widgets";
import { Icon } from "@/ui/Icon";
import { Button, IconButton, Menu } from "@/ui/primitives";
import { Dialog as KDialog } from "@kobalte/core/dialog";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import type { JSX } from "@solidjs/web";
import { createMemo, createSignal, createStore, For, Match, Show, snapshot, Switch, untrack } from "solid-js";
import { formErrors, GITHUB_EVENTS, ISSUE_EVENTS, newTrigger, SLACK_EVENTS, splitList, TRIGGER_ICONS, TRIGGER_LABELS, type Automation, type AutomationConfig, type IssueTrigger, type Trigger, type TriggerKind } from "./model";
import { change, failure, saveAutomation } from "./store";

const KINDS = Object.keys(TRIGGER_LABELS) as TriggerKind[];
const ACTIONS: Option<string>[] = [
  { value: "new_session", label: "Start new session", detail: "Start a fresh session for every trigger." },
  { value: "reuse", label: "Continue one session", detail: "The first run starts a session; later runs continue it." },
  { value: "code_scan", label: "Code scan", detail: "Start a fresh read-only code scan for every trigger." },
];
/** Actions that need choices this form doesn't have keep what they were saved with. */
const OTHER_ACTIONS: Record<string, string> = { existing_session: "Message existing session", zapper: "Send to Intern", auto_triage: "Auto-triage" };
const PERMISSIONS: Option<string>[] = [{ value: "workspace-write", label: "Workspace edits" }, { value: "auto", label: "Auto" }, { value: "danger-full-access", label: "Full access" }];
const REPEATS: Option<string>[] = [{ value: "hourly", label: "Every hour" }, { value: "daily", label: "Every day" }, { value: "weekdays", label: "Weekdays" }, { value: "custom", label: "Custom schedule" }];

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

function ScheduleFields(props: { trigger: Extract<Trigger, { _tag: "schedule" }>; onChange: (change: (trigger: Extract<Trigger, { _tag: "schedule" }>) => void) => void }) {
  const parts = () => props.trigger.cron.trim().split(/\s+/);
  const simple = (value: string | undefined) => /^\d{1,2}$/.test(value ?? "");
  const known = () => {
    const [m, h, dom, month, dow] = parts();
    if (!simple(m) || dom !== "*" || month !== "*") return "custom";
    if (h === "*") return dow === "*" ? "hourly" : "custom";
    if (!simple(h)) return "custom";
    return dow === "*" ? "daily" : dow === "1-5" || dow === "MON-FRI" ? "weekdays" : "custom";
  };
  const [custom, setCustom] = createSignal(untrack(() => known() === "custom"));
  const repeat = () => (custom() ? "custom" : known());
  const time = () => { const [m, h] = parts(); return `${(simple(h) ? h! : "9").padStart(2, "0")}:${(simple(m) ? m! : "0").padStart(2, "0")}`; };
  const cron = (value: string) => props.onChange(trigger => { trigger.cron = value; trigger.onceAt = null; });
  const pick = (kind: string, at = time()) => {
    setCustom(kind === "custom");
    const [hour, minute] = at.split(":").map(Number);
    if (kind === "hourly") cron(`${minute} * * * *`);
    else if (kind !== "custom") cron(`${minute} ${hour} * * ${kind === "weekdays" ? "MON-FRI" : "*"}`);
  };
  return (
    <div class="am-fields">
      <div class="am-field"><span>Repeats</span><Select label="Repeats" value={repeat()} options={REPEATS} onChange={kind => pick(kind)} /></div>
      <Show when={repeat() === "daily" || repeat() === "weekdays"}><Field label="Time"><input class="st-field" type="time" value={time()} onChange={event => event.currentTarget.value && pick(repeat(), event.currentTarget.value)} /></Field></Show>
      <Show when={custom()}><Field label="Cron"><input class="st-field" data-mono="true" value={props.trigger.cron} placeholder="min hour day month weekday" onInput={event => cron(event.currentTarget.value)} /></Field></Show>
    </div>
  );
}

/** When a Linear or Jira issue starts a run, and what the run writes back on it. */
function IssueFields(props: { trigger: IssueTrigger; onChange: (change: (trigger: IssueTrigger) => void) => void }) {
  const jira = () => props.trigger._tag === "jira";
  const status = (key: "startStatus" | "reviewStatus", label: string) => {
    const text = untrack(() => props.trigger[key] ?? "");
    return <Field label={label}><input class="st-field" value={text} placeholder="Don’t change it" onInput={event => { const value = event.currentTarget.value.trim(); props.onChange(trigger => { if (value) trigger[key] = value; else delete trigger[key]; }); }} /></Field>;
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
      <div class="am-switch">
        <span>Comment on the issue with the chat and its pull request</span>
        <Toggle label="Comment on the issue" checked={props.trigger.comment !== false} onChange={comment => props.onChange(trigger => { trigger.comment = comment; })} />
      </div>
      <div class="am-fields">
        {status("startStatus", "Status when work starts")}
        {status("reviewStatus", "Status when a pull request opens")}
      </div>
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
          </div>
        )}
      </Match>
      <Match when={as("slack")}>
        {trigger => (
          <div class="am-fields">
            <Events options={SLACK_EVENTS} values={trigger().events} onChange={events => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.events = events; })} />
            <ListField label="Channel IDs" placeholder="All channels" values={trigger().channelIds} onChange={values => edit<Extract<Trigger, { _tag: "slack" }>>(t => { t.channelIds = values; })} />
          </div>
        )}
      </Match>
    </Switch>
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
  const action = () => (draft.config.action === "new_session" && draft.config.reuseSession ? "reuse" : draft.config.action);
  const actions = () => (OTHER_ACTIONS[draft.config.action] ? [...ACTIONS, { value: draft.config.action, label: OTHER_ACTIONS[draft.config.action]! }] : ACTIONS);
  const setAction = (value: string) => setDraft(({ config }) => {
    config.action = value === "reuse" ? "new_session" : value;
    if (value === "reuse") { config.reuseSession = true; config.queue.maxConcurrency = 1; }
    else delete config.reuseSession;
  });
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
          <div class="dialog-header"><KDialog.Title class="dialog-title">{old ? "Edit automation" : "New automation"}</KDialog.Title><KDialog.CloseButton class="dialog-close" aria-label="Close dialog"><Icon name="close" size={14} /></KDialog.CloseButton></div>
          <div class="am-form">
            <Field label="Name" error={shown("name")}><input class="st-field" value={draft.config.name} placeholder="Automation name" onInput={event => patch({ name: event.currentTarget.value })} /></Field>
            <section>
              <div class="am-section-head">
                <h3>Triggers</h3>
                <Menu placement="bottom-end" trigger={trigger => <button {...trigger} type="button" class="btn" data-variant="ghost" data-size="sm"><Icon name="plus" size={14} />Add</button>}
                  items={KINDS.map(kind => ({ label: TRIGGER_LABELS[kind], icon: TRIGGER_ICONS[kind], onSelect: () => setDraft(({ config }) => { config.triggers.push(newTrigger(kind)); }) }))} />
              </div>
              <For each={draft.config.triggers} fallback={<p class="am-card am-muted">Add a schedule, an event, or a manual trigger.</p>}>
                {(trigger, index) => (
                  <div class="am-card">
                    <div class="am-card-head"><Icon name={TRIGGER_ICONS[trigger._tag]} size={14} /><b>{TRIGGER_LABELS[trigger._tag]}</b><IconButton icon="close" label={`Remove ${TRIGGER_LABELS[trigger._tag]} trigger`} size="sm" iconSize={12} onClick={() => { const at = index(); setDraft(({ config }) => { config.triggers.splice(at, 1); }); }} /></div>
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
              <div class="am-card am-settings">
                <div><span>Project</span><Select label="Project" value={draft.config.projectId} options={props.projects} disabled={!!old} onChange={projectId => patch({ projectId })} /></div>
                <div><span>Action</span><Select label="Action" value={action()} options={actions()} onChange={setAction} /></div>
                <div><span>Model</span><ModelPicker label="Model" harness={draft.config.agent.harness} model={draft.config.agent.model ?? null} agentDefaultLabel="Default model" onChange={(harness, model) => { if (harness) setDraft(({ config }) => { config.agent = { ...config.agent, harness, model, reasoning: null, modelOptions: {} }; }); }} /></div>
                <div><span>Permissions</span><Select label="Permissions" value={draft.config.agent.sandbox} options={PERMISSIONS} onChange={sandbox => setDraft(({ config }) => { config.agent.sandbox = sandbox; })} /></div>
              </div>
            </section>
            <Show when={error()}>{text => <p class="am-error" role="alert">{text()}</p>}</Show>
          </div>
          <div class="dialog-footer"><Button onClick={props.onClose}>Cancel</Button><Button variant="primary" disabled={saving()} onClick={() => void save()}>{old ? "Save" : "Create"}</Button></div>
        </KDialog.Content>
      </KDialog.Portal>
    </KDialog>
  );
}
