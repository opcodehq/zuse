// An Intern's settings, edited in its panel (crates/ui/src/shell/intern_forms.rs, the compact form).
import { createMemo, createSignal, For, Show, snapshot, untrack } from "solid-js";
import { state } from "@/core/store";
import { navigate } from "@/core/view";
import type { Intern, InternConfig, InternRepository } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { Button } from "@/ui/primitives";
import { Avatar, defaultAvatar } from "./Avatar";
import { CharacterPicker, LimitOptions, MemoryOptions, OptionRow } from "./CharacterPicker";
import { cloudInterns } from "./cloud";
import { InternModelPicker, InternSelect } from "./Controls";
import { computerOptions, repositoryName, projectLabel } from "./form-options";
import { setEditingIntern } from "./panel";
import { removalNote, removeIntern, type Removal } from "./RemoveIntern";
import { act, command, commandState, openIntern } from "./state";

type Patch = Partial<InternConfig>;
const same = (a: InternRepository, b: InternRepository) => a.spaceId === b.spaceId && a.deviceId === b.deviceId;

export function InternSettings(props: { intern: Intern }) {
  const id = untrack(() => props.intern.id);
  const [draft, setDraft] = createSignal<InternConfig>(untrack(() => structuredClone(snapshot(props.intern.config))));
  const [error, setError] = createSignal<string | null>(null);
  const [advanced, setAdvanced] = createSignal(false);
  const patch = (value: Patch) => setDraft(d => ({ ...d, ...value }));
  const close = () => setEditingIntern(null);
  const save = async (event: SubmitEvent) => {
    event.preventDefault();
    const config = { ...draft(), name: draft().name.trim() };
    if (!config.name) return void setError("Give this Intern a name");
    setError(null);
    try {
      await command(id, { type: "configure", config }, config.homeDeviceId);
      close();
    } catch {
      /* The shared command alert retains the exact retry, if delivery is uncertain. */
    }
  };
  const peers = () => state.interns.filter(z => z.id !== id && z.status !== "archived");
  const collaborators = () => draft().collaborators ?? [];
  const toggle = (peer: string) => { const next = collaborators().includes(peer) ? collaborators().filter(p => p !== peer) : [...collaborators(), peer]; patch({ collaborators: next }); };
  return (
    <form class="zp-edit" aria-label="Edit Intern" onSubmit={event => void save(event)}>
      <div class="zp-edit-body">
        <div class="zp-identity">
          <Avatar avatar={draft().avatar ?? defaultAvatar(id)} image={draft().avatarImage} size={48} />
          <label class="zp-field">Name<input value={draft().name} placeholder="Name your Intern" onInput={e => patch({ name: e.currentTarget.value })} /></label>
        </div>
        <div class="zp-field"><span>Character</span><CharacterPicker id={id} config={draft()} onChange={patch} onError={setError} /></div>
        <label class="zp-field"><span class="zp-field-head">What should it do?<small>Optional</small></span>
          <textarea aria-label="What should it do?" rows={4} value={draft().purpose} onInput={e => patch({ purpose: e.currentTarget.value })} />
        </label>
        <Repositories value={draft().repositories} onChange={repositories => patch({ repositories })} />
        <div class="zp-field">
          <button type="button" class="zp-disclosure" aria-expanded={advanced() ? "true" : "false"} onClick={() => setAdvanced(open => !open)}>Advanced<Icon name={advanced() ? "alt-arrow-down" : "alt-arrow-right"} size={11} /></button>
          <Show when={advanced()}>
            <div class="zp-options">
              <OptionRow title="Model" note="Change it later from the Intern's chat"><InternModelPicker label="Model" deviceId={draft().homeDeviceId} value={draft().coordinatorModel} onChange={coordinatorModel => patch({ coordinatorModel })} /></OptionRow>
              <OptionRow title="Runs on" note="Where the Intern itself lives"><span class="zp-option-value">{state.devices[draft().homeDeviceId]?.name ?? "This computer"}</span></OptionRow>
              <OptionRow title="Threads run on" note="Default device for new threads"><InternSelect label="Threads run on" value={draft().workerDeviceId} options={computerOptions()} onChange={workerDeviceId => patch({ workerDeviceId })} /></OptionRow>
              <MemoryOptions config={draft()} onChange={patch} />
              <Show when={peers().length}>
                <div class="zp-option zp-option-tall"><span><strong>Collaborators</strong><small>Enable on both Interns to exchange questions and read Markdown in each other’s shared/ folder.</small></span>
                  <div class="zp-chips"><For each={peers()}>{peer => <button type="button" class="zp-chip" aria-pressed={collaborators().includes(peer.id) ? "true" : "false"} onClick={() => toggle(peer.id)}>{peer.config.name}</button>}</For></div>
                </div>
              </Show>
              <LimitOptions config={draft()} onChange={patch} />
            </div>
          </Show>
        </div>
        <Manage intern={props.intern} />
      </div>
      <footer class="zp-edit-foot">
        <Show when={error()}><p class="zp-error" role="alert">{error()}</p></Show>
        <Button type="button" variant="ghost" onClick={close}>Cancel</Button>
        <Button type="submit" variant="primary" disabled={commandState.busy || state.connection.kind !== "connected"}>{commandState.busy ? "Saving…" : "Save changes"}</Button>
      </footer>
    </form>
  );
}

function Repositories(props: { value: InternRepository[]; onChange: (value: InternRepository[]) => void }) {
  const [query, setQuery] = createSignal("");
  const all = createMemo(() => Object.values(state.spaces).map(s => ({ spaceId: s.id, deviceId: s.deviceId, name: projectLabel(s), ownName: s.name ?? "", path: s.path }))
    .sort((a, b) => a.name.localeCompare(b.name)));
  const shown = () => all().filter(row => `${row.name} ${row.ownName} ${row.path}`.toLowerCase().includes(query().trim().toLowerCase()));
  const on = (row: InternRepository) => props.value.some(r => same(r, row));
  const toggle = (row: InternRepository) => props.onChange(on(row) ? props.value.filter(r => !same(r, row)) : [...props.value, { spaceId: row.spaceId, deviceId: row.deviceId }]);
  return (
    <div class="zp-field" role="group" aria-label="Repositories">
      <span class="zp-field-head"><span>Repositories<small>Threads this Intern starts work in the ones you pick.</small></span>
        <Button type="button" size="sm" icon="plus" onClick={() => navigate({ kind: "newProject" })}>Add</Button>
      </span>
      <Show when={all().length} fallback={<p class="zp-ov-empty">No projects yet. Add one from GitHub or a folder on this device.</p>}>
        <label class="zp-search"><Icon name="palette-search" size={14} /><input aria-label="Search repositories" placeholder="Search by name or path" value={query()} onInput={e => setQuery(e.currentTarget.value)} /></label>
        <Show when={props.value.length}>
          <div class="zp-chips">
            <For each={props.value}>{row => <button type="button" class="zp-chip" aria-pressed="true" aria-label={`Remove ${repositoryName(row)}`} onClick={() => toggle(row)}>{repositoryName(row)}<Icon name="close" size={10} /></button>}</For>
          </div>
        </Show>
        <div class="zp-repos">
          <For each={shown()} fallback={<p class="zp-ov-empty">No repositories match “{query()}”. Try part of the name or folder path.</p>}>
            {row => (
              <button type="button" role="checkbox" aria-checked={on(row) ? "true" : "false"} onClick={() => toggle(row)}>
                <Icon name="folder" size={13} /><span>{row.name}</span><small title={row.path}>{row.path}</small><Show when={on(row)}><Icon name="check" size={13} class="zp-repo-check" /></Show>
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function Manage(props: { intern: Intern }) {
  const [sure, setSure] = createSignal<Removal | null>(null);
  const fresh = async () => {
    try {
      const next = await command(props.intern.id, { type: "freshConversation" });
      if (!next) return;
      setEditingIntern(null);
      await Promise.resolve();
      openIntern(next);
    } catch {
      /* shared alert */
    }
  };
  const busy = () => commandState.busy || !!cloudInterns.deleting;
  return (
    <div class="zp-field zp-manage" role="group" aria-label="Manage">
      <h3>Manage</h3>
      <button type="button" class="zp-line" disabled={busy()} onClick={() => void fresh()}><Icon name="restart" size={14} />Start a fresh conversation</button>
      <Show when={props.intern.status !== "stopped"}><button type="button" class="zp-line" disabled={busy()} onClick={() => act(props.intern.id, { type: "setStatus", status: "stopped" })}><Icon name="stop" size={14} />Stop Intern</button></Show>
      <Show when={sure()} fallback={<>
        <button type="button" class="zp-line" onClick={() => setSure("archive")}><Icon name="archive-minimalistic" size={14} />Archive Intern and threads</button>
        <button type="button" class="zp-line" data-danger="true" onClick={() => setSure("delete")}><Icon name="trash-bin-minimalistic" size={14} />Delete…</button>
      </>}>
        {kind => (
          <div class="zp-sure" role="alertdialog" aria-label={kind() === "delete" ? "Delete Intern?" : "Archive Intern?"}>
            <p>{removalNote(props.intern, kind())}</p>
            <Show when={cloudInterns.deleteError}>{text => <p class="zp-error" role="alert">{text()}</p>}</Show>
            <Button type="button" size="sm" onClick={() => setSure(null)}>Cancel</Button>
            <Button type="button" size="sm" variant="danger" disabled={busy()} onClick={() => void removeIntern(props.intern, kind())}>{kind() === "delete" ? "Delete Intern" : "Archive Intern"}</Button>
          </div>
        )}
      </Show>
    </div>
  );
}
