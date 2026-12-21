// New Intern in the hosted app, where every Intern runs on a cloud computer of its own
// (crates/ui/src/shell/intern_forms.rs).
import { navigate } from "@/core/view";
import { uuid } from "@/core/util";
import type { InternConfig } from "@/core/intern-types";
import { PageBar } from "@/features/workspace/PageBar";
import { Icon } from "@/ui/Icon";
import { ModelSelect } from "@/ui/ModelSelect";
import { Button } from "@/ui/primitives";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { Avatar, defaultAvatar } from "./Avatar";
import { CharacterPicker, MemoryOptions, OptionRow } from "./CharacterPicker";
import { clearCloudInternError, cloudInterns, createCloudIntern, loadLaunchOptions, openCloudIntern } from "./cloud";
import { coordinatorFor, defaultModel, launchModels, launchRefusal } from "./cloud-model";
import { InternSelect } from "./Controls";
import { StarterTemplates } from "./StarterTemplates";
import { applyInternTemplate, type InternTemplate } from "./templates";
import "./interns.css";

/** The computer sets its own ids when it starts, so a launch leaves them empty. */
const blank = (id: string): InternConfig => ({
  name: "", purpose: "", homeDeviceId: "", workerDeviceId: "", repositories: [], coordinatorModel: { harness: "claude-code", model: null },
  maxConcurrentWorkers: 32, maxFollowups: 3, avatar: defaultAvatar(id),
});

export function NewCloudIntern() {
  // One id for the whole form: a second press after a lost reply is the same launch, never a second computer.
  const id = uuid();
  const [draft, setDraft] = createSignal(blank(id));
  const [templateId, setTemplateId] = createSignal<string | null>(null);
  const [projectId, setProjectId] = createSignal("");
  const [modelKey, setModelKey] = createSignal("");
  const [more, setMore] = createSignal(false);
  const [problem, setProblem] = createSignal<string | null>(null);
  createEffect(() => true, () => { clearCloudInternError(); void loadLaunchOptions(); });

  const launch = () => cloudInterns.launch;
  const patch = (value: Partial<InternConfig>) => setDraft(d => ({ ...d, ...value }));
  const applyTemplate = (template: InternTemplate) => {
    setDraft(d => applyInternTemplate(d, template));
    setTemplateId(template.id);
    setProblem(null);
  };
  // With one project there is nothing to choose.
  const project = createMemo(() => launch().projects.find(p => p.projectId === projectId()) ?? (launch().projects.length === 1 ? launch().projects[0]! : null));
  const projectName = (row: { projectId: string; [key: string]: unknown }) => (typeof row.repositoryIdentity === "string" && row.repositoryIdentity ? row.repositoryIdentity : row.projectId);
  const models = createMemo(() => launchModels(launch().offers));
  const model = createMemo(() => models().find(row => row.key === modelKey()) ?? defaultModel(models()));

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const picked = model();
    const target = project();
    const wrong = !draft().name.trim() ? "Give this Intern a name" : !target ? (projectId() ? "Choose an available Cloud project" : "Choose a Cloud project") : launch().unavailable ?? launchRefusal(launch().offers, picked);
    setProblem(wrong);
    if (wrong || !target || !picked) return;
    if (await createCloudIntern(id, { ...draft(), coordinatorModel: coordinatorFor(picked.agent, picked.model) }, target, picked)) openCloudIntern(id);
  };
  const count = (label: string, key: "maxConcurrentWorkers" | "maxFollowups", min: number) => (
    <input class="zp-count" type="number" aria-label={label} min={min} max="32" required value={draft()[key]} onInput={e => { if (!Number.isNaN(e.currentTarget.valueAsNumber)) patch({ [key]: e.currentTarget.valueAsNumber }); }} />
  );
  return (
    <>
      <PageBar />
      <div class="zp-config">
        <button type="button" class="zp-back" onClick={() => navigate({ kind: "interns", internId: "" })}><Icon name="alt-arrow-left" size={14} />Interns</button>
        <h1>New Intern</h1>
        <p class="zp-muted">An agent that looks after your projects.</p>
        <form onSubmit={event => void submit(event)} class="zp-form">
          <StarterTemplates selectedId={templateId()} onSelect={applyTemplate} />
          <div class="zp-new-name">
            <button type="button" aria-label="Change character" title="Change character" onClick={() => setMore(true)}><Avatar avatar={draft().avatar ?? defaultAvatar(id)} image={draft().avatarImage} size={40} /></button>
            <input aria-label="Name" value={draft().name} placeholder="Name your Intern" onInput={e => patch({ name: e.currentTarget.value })} />
          </div>
          <textarea aria-label="Purpose" rows={4} value={draft().purpose} placeholder="What should it take care of? You can also tell it later in chat." onInput={e => patch({ purpose: e.currentTarget.value })} />
          <div class="zp-form-grid">
            <label>Runs on
              <InternSelect label="Runs on" value="cloud" options={[{ value: "cloud", label: "Cloud", icon: "cloud" }]} onChange={() => {}} />
            </label>
            <label>Works in
              <InternSelect label="Works in" value={project()?.projectId ?? (launch().loading ? "Loading…" : "Choose a project")} disabled={!launch().projects.length}
                options={launch().projects.map(row => ({ value: row.projectId, label: projectName(row), icon: "folder" }))} onChange={setProjectId} />
            </label>
          </div>
          <Show when={launch().loaded && !launch().loading && !launch().error && !launch().projects.length}>
            <p class="zp-muted">Add a repository to Cloud first. <button type="button" class="zp-link" onClick={() => navigate({ kind: "settings", section: "cloud" })}>Cloud settings</button></p>
          </Show>
          <button type="button" class="zp-more-options" aria-expanded={more() ? "true" : "false"} onClick={() => setMore(value => !value)}><Icon name={more() ? "alt-arrow-down" : "alt-arrow-right"} size={12} />More options</button>
          <Show when={more()}>
            <CharacterPicker id={id} config={draft()} onChange={patch} onError={setProblem} />
            <div class="zp-options">
              <OptionRow title="Model" note="Change it later from the Intern's chat">
                <ModelSelect label="Model" value={model()?.key ?? ""} placeholder={launch().loading ? "Loading models…" : "Choose a model"} disabled={!models().length} width={200}
                  options={models().map(row => ({ key: row.key, label: row.label, provider: row.harness, providerLabel: row.harness === "zuse" ? "Zuse" : row.agentName, description: row.connectionId ? undefined : "Uses credits" }))} onChange={setModelKey} />
              </OptionRow>
            </div>
            <MemoryOptions config={draft()} onChange={patch} />
            <div class="zp-options">
              <OptionRow title="Threads at once" note="How many threads it runs in parallel">{count("Threads at once", "maxConcurrentWorkers", 1)}</OptionRow>
              <OptionRow title="Follow-ups per thread" note="Automatic nudges before a thread waits for you">{count("Follow-ups per thread", "maxFollowups", 0)}</OptionRow>
            </div>
          </Show>
          <Show when={problem() ?? cloudInterns.createError}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
          <Show when={launch().error}>{text => <p class="zp-error" role="alert">{text()} <button type="button" class="zp-link" onClick={() => void loadLaunchOptions()}>Retry</button></p>}</Show>
          <div class="zp-form-actions">
            <Button type="button" onClick={() => navigate({ kind: "interns", internId: "" })}>Cancel</Button>
            <Button type="submit" variant="primary" disabled={cloudInterns.creating || !launch().loaded || launch().loading || !!launch().error}>{cloudInterns.creating ? "Creating…" : "Create Intern"}</Button>
          </div>
        </form>
      </div>
    </>
  );
}
