// New Intern: a dialog over whatever is open. Who it is on the left; where and how it runs on the right
// (crates/ui/src/shell/intern_forms.rs).
import type { JSX } from "@solidjs/web";
import "./interns.css";
import { createEffect, createMemo, createSignal, Show } from "solid-js";
import type { InternConfig } from "@/core/intern-types";
import { state } from "@/core/store";
import { uuid } from "@/core/util";
import { navigate } from "@/core/view";
import { Icon } from "@/ui/Icon";
import { ModelSelect } from "@/ui/ModelSelect";
import { Button, Dialog, Menu } from "@/ui/primitives";
import { Avatar, defaultAvatar } from "./Avatar";
import { CharacterPicker, LimitOptions, MemoryOptions } from "./CharacterPicker";
import { clearCloudInternError, cloudInterns, createCloudIntern, hostedInterns, loadLaunchOptions, openCloudIntern } from "./cloud";
import { coordinatorFor, defaultModel, launchModels, launchRefusal } from "./cloud-model";
import { InternModelPicker, InternSelect } from "./Controls";
import { computerOptions, repositoryName, projectLabel } from "./form-options";
import { StarterTemplates } from "./StarterTemplates";
import { command, commandState, openIntern, setNewInternOpen } from "./state";
import { applyInternTemplate } from "./templates";

const close = () => { clearCloudInternError(); setNewInternOpen(false); };

export function NewInternDialog() {
  // The hosted app has no computer of its own: a new Intern there always runs on Cloud.
  return (
    <Dialog open class="zp-new" title="New Intern" description="An agent that looks after your projects." onOpenChange={open => { if (!open) close(); }}>
      <Show when={hostedInterns()} fallback={<Show when={state.localDeviceId} fallback={<p class="zp-muted">Loading computers…</p>}><OnComputer /></Show>}><OnCloud /></Show>
    </Dialog>
  );
}

function useDraft(home: string) {
  const id = uuid();
  const [draft, setDraft] = createSignal<InternConfig>({
    name: "", purpose: "", homeDeviceId: home, workerDeviceId: home, repositories: [],
    coordinatorModel: { harness: state.harnesses.find(h => h.id !== "mock")?.id ?? "claude-code", model: null },
    maxConcurrentWorkers: 32, maxFollowups: 3, avatar: defaultAvatar(id),
  });
  return { id, draft, patch: (value: Partial<InternConfig>) => setDraft(d => ({ ...d, ...value })), setDraft };
}

function Form(props: { form: ReturnType<typeof useDraft>; places: JSX.Element; model: JSX.Element; problem: string | null; busy: boolean; disabled: boolean; onProblem: (text: string | null) => void; onSubmit: () => void }) {
  const [picking, setPicking] = createSignal(false);
  const [template, setTemplate] = createSignal<string | null>(null);
  const draft = () => props.form.draft();
  return (
    <form class="zp-new-form" onSubmit={event => { event.preventDefault(); props.onSubmit(); }}>
      <div class="zp-new-columns">
        <div class="zp-new-column">
          <div class="zp-new-name">
            <button type="button" class="zp-new-face" aria-label="Change character" title="Change character" aria-expanded={picking() ? "true" : "false"} onClick={() => setPicking(open => !open)}>
              <Avatar avatar={draft().avatar ?? defaultAvatar(props.form.id)} image={draft().avatarImage} size={32} /><span><Icon name="pen" size={9} /></span>
            </button>
            <input autofocus aria-label="Name" value={draft().name} placeholder="Name your Intern" onInput={e => props.form.patch({ name: e.currentTarget.value })} />
          </div>
          <Show when={picking()}><CharacterPicker id={props.form.id} config={draft()} onChange={props.form.patch} onError={props.onProblem} /></Show>
          <textarea aria-label="Purpose" rows={4} value={draft().purpose} placeholder="What should it take care of? You can also tell it later in chat." onInput={e => props.form.patch({ purpose: e.currentTarget.value })} />
          <StarterTemplates selectedId={template()} onSelect={row => { props.form.setDraft(d => applyInternTemplate(d, row)); setTemplate(row.id); props.onProblem(null); }} />
        </div>
        <div class="zp-new-column">
          <div class="zp-new-places">{props.places}</div>
          <div class="zp-field"><span>Model</span>{props.model}</div>
          <div class="zp-options" data-card="true"><MemoryOptions config={draft()} onChange={props.form.patch} /><LimitOptions config={draft()} onChange={props.form.patch} /></div>
        </div>
      </div>
      <Show when={props.problem}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
      <Button type="submit" variant="primary" disabled={props.busy || props.disabled}>{props.busy ? "Creating…" : "Create Intern"}</Button>
    </form>
  );
}

function OnComputer() {
  const form = useDraft(state.localDeviceId ?? "");
  const [problem, setProblem] = createSignal<string | null>(null);
  const create = async () => {
    const config = { ...form.draft(), name: form.draft().name.trim() };
    if (!config.name) return void setProblem("Give this Intern a name");
    setProblem(null);
    try {
      const intern = await command(form.id, { type: "create", config }, config.homeDeviceId);
      close();
      if (!intern) return;
      await Promise.resolve();
      openIntern(intern);
    } catch {
      /* The dialog shows the shared command error; the same id makes a second try safe. */
    }
  };
  const move = (device: string) => form.patch({ homeDeviceId: device, workerDeviceId: device, repositories: form.draft().repositories.filter(r => r.deviceId === device) });
  return (
    <Form form={form} busy={commandState.busy} disabled={state.connection.kind !== "connected"} problem={problem() ?? commandState.error} onProblem={setProblem} onSubmit={() => void create()}
      places={<>
        <div class="zp-field"><span>Runs on</span><InternSelect label="Runs on" value={form.draft().homeDeviceId} options={computerOptions()} onChange={move} /></div>
        <div class="zp-field"><span>Works in</span><WorksIn config={form.draft()} onChange={repositories => form.patch({ repositories })} /></div>
      </>}
      model={<InternModelPicker label="Model" deviceId={form.draft().homeDeviceId} value={form.draft().coordinatorModel} onChange={coordinatorModel => form.patch({ coordinatorModel })} />} />
  );
}

/** Several projects can be picked, so each choice toggles. */
function WorksIn(props: { config: InternConfig; onChange: (value: InternConfig["repositories"]) => void }) {
  const picked = () => props.config.repositories;
  const rows = () => Object.values(state.spaces).filter(s => s.deviceId === props.config.homeDeviceId);
  const on = (spaceId: string) => picked().some(r => r.spaceId === spaceId);
  const label = () => (picked().length ? `${repositoryName(picked()[0]!)}${picked().length > 1 ? ` +${picked().length - 1}` : ""}` : "Choose a project");
  return (
    <Menu placement="bottom-start"
      trigger={attrs => <button {...attrs} type="button" class="zp-select" aria-label="Works in" data-empty={picked().length ? undefined : "true"}><Icon name="folder" size={13} /><span>{label()}</span><Icon name="alt-arrow-down" size={12} /></button>}
      items={[
        ...rows().map(s => ({
          label: projectLabel(s), icon: on(s.id) ? "check" : "folder",
          onSelect: () => props.onChange(on(s.id) ? picked().filter(r => r.spaceId !== s.id) : [...picked(), { spaceId: s.id, deviceId: s.deviceId }]),
        })),
        ...(rows().length ? [{ label: "", separator: true }] : []),
        { label: "Add project…", icon: "plus", onSelect: () => { close(); navigate({ kind: "newProject" }); } },
      ]} />
  );
}

function OnCloud() {
  // One id for the whole form: a second press after a lost reply is the same launch, never a second computer.
  // The computer sets its own ids when it starts, so a launch leaves them empty.
  const form = useDraft("");
  const [projectId, setProjectId] = createSignal("");
  const [modelKey, setModelKey] = createSignal("");
  const [problem, setProblem] = createSignal<string | null>(null);
  createEffect(() => true, () => { clearCloudInternError(); void loadLaunchOptions(); });
  const launch = () => cloudInterns.launch;
  // With one project there is nothing to choose.
  const project = createMemo(() => launch().projects.find(p => p.projectId === projectId()) ?? (launch().projects.length === 1 ? launch().projects[0]! : null));
  const projectName = (row: { projectId: string; [key: string]: unknown }) => (typeof row.repositoryIdentity === "string" && row.repositoryIdentity ? row.repositoryIdentity : row.projectId);
  const models = createMemo(() => launchModels(launch().offers));
  const model = createMemo(() => models().find(row => row.key === modelKey()) ?? defaultModel(models()));
  const create = async () => {
    const picked = model();
    const target = project();
    const wrong = !form.draft().name.trim() ? "Give this Intern a name" : !target ? (projectId() ? "Choose an available Cloud project" : "Choose a Cloud project") : launch().unavailable ?? launchRefusal(launch().offers, picked);
    setProblem(wrong);
    if (wrong || !target || !picked) return;
    if (!(await createCloudIntern(form.id, { ...form.draft(), coordinatorModel: coordinatorFor(picked.agent, picked.model) }, target, picked))) return;
    close();
    openCloudIntern(form.id);
  };
  const settings = () => { close(); navigate({ kind: "settings", section: "cloud" }); };
  return (
    <Form form={form} busy={cloudInterns.creating} disabled={!launch().loaded || launch().loading || !!launch().error} problem={problem() ?? cloudInterns.createError} onProblem={setProblem} onSubmit={() => void create()}
      places={<>
        <div class="zp-field"><span>Runs on</span><InternSelect label="Runs on" value="cloud" options={[{ value: "cloud", label: "Cloud", icon: "cloud" }]} onChange={() => {}} /></div>
        <div class="zp-field"><span>Works in</span>
          <InternSelect label="Works in" value={project()?.projectId ?? (launch().loading ? "Loading…" : "Choose a project")} disabled={!launch().projects.length}
            options={launch().projects.map(row => ({ value: row.projectId, label: projectName(row), icon: "folder" }))} onChange={setProjectId} />
        </div>
        <Show when={launch().loaded && !launch().loading && !launch().error && !launch().projects.length}>
          <p class="zp-muted">Add a repository to Cloud first. <button type="button" class="zp-link" onClick={settings}>Cloud settings</button></p>
        </Show>
        <Show when={launch().error}>{text => <p class="zp-error" role="alert">{text()} <button type="button" class="zp-link" onClick={() => void loadLaunchOptions()}>Retry</button></p>}</Show>
      </>}
      model={<ModelSelect modal label="Model" value={model()?.key ?? ""} placeholder={launch().loading ? "Loading models…" : "Choose a model"} disabled={!models().length}
        options={models().map(row => ({ key: row.key, label: row.label, provider: row.harness, providerLabel: row.harness === "zuse" ? "Zuse" : row.agentName, description: row.connectionId ? undefined : "Uses credits" }))} onChange={setModelKey} />} />
  );
}
