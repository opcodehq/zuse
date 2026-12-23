// Project automations: what this computer runs on a schedule or when something happens
// (crates/ui/src/shell/automations.rs).
import { state } from "@/core/store";
import { uuid } from "@/core/util";
import { clearDraft, setDraft, snapshotDraft } from "@/features/composer/drafts";
import { submit } from "@/features/composer/send";
import { defaults } from "@/features/composer/catalog";
import { newChat } from "@/features/sidebar/actions";
import { projectKey, spaceName } from "@/features/sidebar/model";
import { Select, Switch } from "@/features/settings/widgets";
import { PageBar } from "@/features/workspace/PageBar";
import { Icon } from "@/ui/Icon";
import { Button, Dialog, IconButton, Menu, toast, Tooltip, type MenuItem } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, flush, For, Show, snapshot } from "solid-js";
import { Editor } from "./Editor";
import { History } from "./History";
import { attention, connectTarget, describe, filterRows, fromTemplate, newConfig, statusText, TRIGGER_ICONS, type AgentConfig, type Automation, type AutomationConfig, type Template } from "./model";
import { automationCall, automations, change, failure, loadAutomations, saveAutomation } from "./store";
import "@/features/settings/settings.css";
import "./automations.css";

const REFRESH = 10_000;
const SUGGEST = "Look at this project's recent work and suggest automations worth setting up. For each, explain the trigger, what the agent would do and why it helps.";

/** What a new automation runs with until its author picks something else: the last choice in the composer. */
function newAgent(): AgentConfig {
  const saved = defaults();
  const harness = saved.harness ?? state.harnesses.find(h => h.id !== "mock")?.id ?? "claude-code";
  return { harness, model: saved.models[harness]?.id ?? null, sandbox: "workspace-write", plan: false };
}

export function AutomationsPage() {
  const [editing, setEditing] = createSignal<{ old?: Automation; config: AutomationConfig } | null>(null);
  const [history, setHistory] = createSignal<string | null>(null);
  const [removing, setRemoving] = createSignal<Automation | null>(null);
  const [category, setCategory] = createSignal("all");
  const projects = createMemo(() => Object.values(state.spaces).filter(space => space.deviceId === state.localDeviceId).sort((a, b) => spaceName(a).localeCompare(spaceName(b))));
  const projectName = (id: string) => { const space = projects().find(row => row.id === id); return space ? spaceName(space) : undefined; };

  createEffect(() => state.localDeviceId, () => {
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => { await loadAutomations(); if (live) timer = setTimeout(() => void load(), REFRESH); };
    void load();
    return () => { live = false; clearTimeout(timer); };
  });

  const run = (row: Automation, work: () => Promise<unknown>, problem: string) =>
    void change(row.id, work).catch(error => toast(`${problem}. ${failure(error)}`, "danger"));
  const runNow = (row: Automation) => run(row, () => automationCall("run", { id: row.id, requestId: uuid() }), "Could not start the run");
  const setEnabled = (row: Automation, enabled: boolean) =>
    run(row, () => saveAutomation({ ...snapshot(row.config), enabled }, row), enabled ? "Could not turn on the automation" : "Could not turn off the automation");
  const edit = (row: Automation) => setEditing({ old: snapshot(row), config: structuredClone(snapshot(row.config)) });
  const create = (config: AutomationConfig) => setEditing({ config });
  const actions = (row: Automation): MenuItem[] => [
    { label: "Run now", icon: "action-play", disabled: !row.config.enabled, onSelect: () => runNow(row) },
    { label: "Runs", icon: "automation-runs", onSelect: () => setHistory(row.id) },
    { label: "Edit", icon: "automation-edit", onSelect: () => edit(row) },
    { label: "Duplicate", icon: "copy", onSelect: () => { const config = structuredClone(snapshot(row.config)); create({ ...config, name: `${config.name} (copy)`, enabled: false }); } },
    { label: "", separator: true },
    { label: "Delete", icon: "trash-bin-minimalistic", danger: true, onSelect: () => setRemoving(snapshot(row)) },
  ];
  /** Ask an agent in a new chat of the project. A finished question is sent; what somebody was writing there stays. */
  const ask = (project: string | undefined, text: string, send = true) => {
    const space = project ? state.spaces[project] : undefined;
    newChat(space ? projectKey(space) : undefined);
    flush();
    const kept = snapshotDraft("");
    setDraft("", { ...kept, text });
    flush();
    if (!send) return requestAnimationFrame(() => document.querySelector<HTMLTextAreaElement>(".cmp-input")?.focus());
    void submit({ openModelPicker: () => {} }).then(() => {
      if (snapshotDraft("").text) return; // It wasn't sent, and says why.
      if (kept.text.trim()) setDraft("", kept);
      else clearDraft("");
    });
  };
  const [query, setQuery] = createSignal("");
  const shownRows = createMemo(() => filterRows(automations.rows ?? [], query()));
  const first = () => projects()[0]?.id;

  const categories = createMemo(() => [...new Set((automations.templates ?? []).map(row => row.category))]);
  const templates = createMemo(() => (automations.templates ?? []).filter(row => category() === "all" || row.category === category()));
  const opened = () => automations.rows?.find(row => row.id === history());
  const start = (make: (project: string) => AutomationConfig) => { const project = projects()[0]; if (project) create(make(project.id)); };

  return (
    <>
      <PageBar />
      <div class="am-scroll">
        <section class="am-page" aria-label="Automations">
          <header class="am-header">
            <div><h1>Automations</h1><p>Run agents on a schedule or when something happens.</p></div>
            <Menu placement="bottom-end" trigger={trigger => <button {...trigger} type="button" class="btn" data-variant="primary"><Icon name="plus" size={14} />New</button>}
              items={[
                { label: "Blank automation", icon: "automation-edit", disabled: !first(), onSelect: () => start(project => newConfig(project, newAgent())) },
                { label: "From a template", icon: "automation-templates", onSelect: () => document.querySelector(".am-templates")?.scrollIntoView({ behavior: "smooth", block: "center" }) },
                { label: "", separator: true },
                { label: "Describe to an agent", icon: "automation-describe", disabled: !first(), onSelect: () => ask(first(), "Create an automation that ", false) },
                { label: "Suggest automations", icon: "automation-suggest", disabled: !first(), onSelect: () => ask(first(), SUGGEST) },
              ]} />
          </header>
          <Show when={automations.error}>
            {error => <div class="st-error" role="alert"><Icon name="danger-triangle" size={16} /><div class="st-error-text">Couldn’t load automations. {error()}</div><Button size="sm" onClick={() => void loadAutomations()}>Retry</Button></div>}
          </Show>
          <Show when={automations.rows} fallback={<Show when={!automations.error}><div class="st-skeleton am-skeleton" /></Show>}>
            {rows => (
              <Show when={rows().length} fallback={<div class="am-empty"><b>No automations yet</b><p>{first() ? "Pick a template below, or describe what you want and let an agent set it up." : "Add a project first. Automations run inside one."}</p>
                <Show when={first()}><div class="am-empty-actions"><Button variant="outline" icon="automation-describe" onClick={() => ask(first(), "Create an automation that ", false)}>Describe to an agent</Button><Button variant="ghost" onClick={() => ask(first(), SUGGEST)}>Suggest for me</Button></div></Show></div>}>
                <div class="am-section">
                  <div class="am-section-head"><h2>Your automations</h2><Show when={rows().length > 6}><input class="st-field am-search" type="search" aria-label="Search automations" placeholder="Search" value={query()} onInput={event => setQuery(event.currentTarget.value)} /></Show></div>
                  <For each={shownRows()} fallback={<p class="am-none">Nothing matches.</p>}>
                    {row => {
                      const busy = () => !!automations.pending[row.id];
                      const status = () => <span class="am-status" data-tone={row.needsApproval ? "strong" : attention(row) ? "danger" : undefined}>{statusText(row)}</span>;
                      const right = () => <Show when={connectTarget(row)} fallback={status()}>{tracker => <Button size="sm" variant="outline" onClick={() => ask(row.config.projectId, `Connect ${tracker()}`)}>Connect {tracker()}</Button>}</Show>;
                      return (
                        <div class="am-row">
                          <button type="button" class="am-row-main" aria-label={`Edit ${row.config.name}`} onClick={() => edit(row)}>
                            <span class="am-glyph"><Icon name={TRIGGER_ICONS[row.config.triggers[0]?._tag ?? "manual"]} size={16} /></span>
                            <span class="am-row-text">
                              <b data-off={row.config.enabled ? undefined : "true"}>{row.config.name}</b>
                              <small>{describe(row, projects().length > 1 ? projectName(row.config.projectId) : undefined)}</small>
                            </span>
                          </button>
                          <Show when={attention(row)} fallback={right()}>{note => <Tooltip content={note()}>{right()}</Tooltip>}</Show>
                          <Switch label={row.config.enabled ? `Turn off ${row.config.name}` : `Turn on ${row.config.name}`} checked={row.config.enabled !== busy()} disabled={busy()} onChange={() => setEnabled(row, !row.config.enabled)} />
                          <Menu placement="bottom-end" items={actions(row)} trigger={trigger => <IconButton {...trigger} icon="more-horizontal" label="More actions" size="sm" />} />
                        </div>
                      );
                    }}
                  </For>
                </div>
              </Show>
            )}
          </Show>
          <Show when={automations.templates}>
            <div class="am-section">
              <div class="am-section-head">
                <h2>Templates</h2>
                <Select label="Template category" value={category()} onChange={setCategory} options={[{ value: "all", label: "All categories" }, ...categories().map(name => ({ value: name, label: name }))]} />
              </div>
              <div class="am-templates">
                <For each={templates()}>
                  {(template: Template) => (
                    <button type="button" class="am-row am-template" disabled={!projects().length} onClick={() => start(project => fromTemplate(snapshot(template), project, newAgent()))}>
                      <span class="am-glyph"><Icon name={TRIGGER_ICONS[template.trigger._tag] ?? "automation-manual"} size={16} /></span>
                      <span class="am-row-text"><b>{template.name}</b><small>{template.description}</small></span>
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
        </section>
      </div>
      <Show when={editing()} keyed>
        {draft => <Editor old={draft.old} config={draft.config} projects={projects().map(space => ({ value: space.id, label: spaceName(space) }))} onClose={() => setEditing(null)} />}
      </Show>
      <Show when={opened()}>{row => <History automation={row()} running={!!automations.pending[row().id]} onRun={() => runNow(row())} onClose={() => setHistory(null)} />}</Show>
      <Dialog open={!!removing()} onOpenChange={open => { if (!open) setRemoving(null); }} title={`Delete ${removing()?.config.name ?? ""}?`} description="Its schedule, triggers and run history go away. Chats it started stay."
        footer={<><Button onClick={() => setRemoving(null)}>Cancel</Button><Button variant="danger" onClick={() => { const row = removing()!; setRemoving(null); run(row, () => automationCall("delete", { id: row.id }), "Could not delete the automation"); }}>Delete</Button></>} />
    </>
  );
}
