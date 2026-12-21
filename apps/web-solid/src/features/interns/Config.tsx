import { InternModelPicker, InternSelect } from "./Controls";
import {
  createMemo,
  createSignal,
  For,
  Show,
  snapshot,
  untrack,
} from "solid-js";
import { state } from "@/core/store";
import { navigate, view } from "@/core/view";
import { uuid } from "@/core/util";
import type { Intern, InternConfig } from "@/core/intern-types";
import { Icon } from "@/ui/Icon";
import { Button } from "@/ui/primitives";
import { CommandAlert } from "./Alert";
import { defaultAvatar } from "./Avatar";
import { CharacterPicker, MemoryOptions } from "./CharacterPicker";
import { hostedInterns } from "./cloud";
import { NewCloudIntern } from "./NewCloudIntern";
import { StarterTemplates } from "./StarterTemplates";
import { command, commandState, openIntern } from "./state";
import { applyInternTemplate, type InternTemplate } from "./templates";

export function ConfigPage() {
  const id = () =>
    view.route.kind === "newIntern" ? view.route.internId : undefined;
  const existing = () => state.interns.find((z) => z.id === id());
  return (
    <Show
      when={!hostedInterns() && ((!id() && state.localDeviceId) || existing())}
      fallback={
        // The hosted app has no computer of its own: a new Intern there always runs on Cloud.
        <Show when={hostedInterns() && !id()} fallback={
          <div class="zp-empty">
            {id() ? "This Intern no longer exists." : "Loading computers…"}
          </div>
        }>
          <NewCloudIntern />
        </Show>
      }
    >
      <For each={[id() ?? "new"]}>
        {(key) => (
          <ConfigForm existing={state.interns.find((z) => z.id === key)} />
        )}
      </For>
    </Show>
  );
}
function ConfigForm(props: { existing?: Intern }) {
  const id = untrack(() => props.existing?.id) ?? uuid();
  const initial = createMemo<InternConfig>(
    () =>
      props.existing?.config ?? {
        name: "",
        purpose: "",
        homeDeviceId: state.localDeviceId ?? "",
        repositories: [],
        coordinatorModel: {
          harness:
            state.harnesses.find((h) => h.id !== "mock")?.id ?? "claude-code",
          model: null,
        },
        workerDeviceId: state.localDeviceId ?? "",
        maxConcurrentWorkers: 32,
        maxFollowups: 3,
        avatar: defaultAvatar(id),
      },
  );
  const [draft, setDraft] = createSignal<InternConfig>(() =>
    untrack(() => structuredClone(snapshot(initial()))),
  );
  const [templateId, setTemplateId] = createSignal<string | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const change = <K extends keyof InternConfig>(
    key: K,
    value: InternConfig[K],
  ) => setDraft((d) => ({ ...d, [key]: value }));
  const applyTemplate = (template: InternTemplate) => {
    setDraft((d) => applyInternTemplate(d, template));
    setTemplateId(template.id);
    setError(null);
  };
  const devices = createMemo(() => Object.values(state.devices));
  const save = async (event: SubmitEvent) => {
    event.preventDefault();
    const config = { ...draft(), name: draft().name.trim() };
    if (!config.name) return void setError("Give this Intern a name.");
    if (!config.homeDeviceId || !config.workerDeviceId)
      return void setError("Choose the coordinator and worker computers.");
    setError(null);
    try {
      const intern = await command(
        id,
        { type: props.existing ? "configure" : "create", config },
        config.homeDeviceId,
      );
      if (intern) {
        await Promise.resolve();
        openIntern(intern);
      }
    } catch {
      /* The shared command alert retains the exact retry, if delivery is uncertain. */
    }
  };
  const computerOptions = () => [
    ...(!devices().some(device => device.id === state.localDeviceId) ? [{ value: state.localDeviceId ?? "", label: "This computer", icon: "monitor" }] : []),
    ...devices().map(device => ({ value: device.id, label: device.name ?? device.id, icon: "monitor" })),
  ];
  const cancel = () =>
    props.existing
      ? openIntern(props.existing)
      : navigate({ kind: "interns", internId: "" });
  return (
    <div class="zp-config">
      <CommandAlert />
      <button type="button" class="zp-back" onClick={cancel}>
        <Icon name="alt-arrow-left" size={14} />
        Interns
      </button>
      <h1>{props.existing ? "Intern settings" : "New Intern"}</h1>
      <p class="zp-muted">
        An Intern is your captain: it runs work across your repositories, asks
        when it needs a decision and keeps its notes between conversations.
      </p>
      <form onSubmit={save} class="zp-form">
        <Show when={!props.existing}>
          <StarterTemplates
            selectedId={templateId()}
            onSelect={applyTemplate}
          />
        </Show>
        <label>
          Name
          <input
            required
            value={draft().name}
            onInput={(e) => change("name", e.currentTarget.value)}
            placeholder="e.g. Release captain"
          />
        </label>
        <label>
          What this Intern is responsible for
          <textarea
            rows={5}
            value={draft().purpose}
            onInput={(e) => change("purpose", e.currentTarget.value)}
            placeholder="Goals, responsibilities, and how you want it to work"
          />
        </label>
        <CharacterPicker id={id} config={draft()} onChange={patch => setDraft(d => ({ ...d, ...patch }))} onError={setError} />
        <div class="zp-form-grid">
          <label>
            Coordinator computer
            <InternSelect label="Coordinator computer" disabled={!!props.existing} value={draft().homeDeviceId}
              options={computerOptions()} onChange={value => change("homeDeviceId", value)} />
          </label>
          <label>
            Worker computer
            <InternSelect label="Worker computer" value={draft().workerDeviceId}
              options={computerOptions()} onChange={value => change("workerDeviceId", value)} />
          </label>
        </div>
        <fieldset>
          <legend>Repositories</legend>
          <p class="zp-muted">
            Threads can work in the repositories you switch on.
          </p>
          <For each={Object.values(state.spaces)}>
            {(space) => (
              <label class="zp-check">
                <input
                  type="checkbox"
                  checked={draft().repositories.some(
                    (r) =>
                      r.spaceId === space.id && r.deviceId === space.deviceId,
                  )}
                  onChange={(e) =>
                    change(
                      "repositories",
                      e.currentTarget.checked
                        ? [
                            ...draft().repositories,
                            { spaceId: space.id, deviceId: space.deviceId },
                          ]
                        : draft().repositories.filter(
                            (r) => r.spaceId !== space.id,
                          ),
                    )
                  }
                />
                <span>
                  {space.name || space.path}
                  <small>
                    {space.path} ·{" "}
                    {state.devices[space.deviceId]?.name ?? "This computer"}
                  </small>
                </span>
              </label>
            )}
          </For>
          <Show when={!Object.keys(state.spaces).length}>
            <p class="zp-muted">
              Add a project to make a repository available here.
            </p>
          </Show>
        </fieldset>
        <div class="zp-form-grid">
          <label>Coordinator model<InternModelPicker label="Coordinator model" deviceId={draft().homeDeviceId} value={draft().coordinatorModel} onChange={value => change("coordinatorModel",value)} /></label>
          <label>
            Concurrent threads
            <input
              type="number"
              min="1"
              max="32"
              required
              value={draft().maxConcurrentWorkers}
              onInput={(e) =>
                change("maxConcurrentWorkers", e.currentTarget.valueAsNumber)
              }
            />
          </label>
          <label>
            Automatic follow-ups
            <input
              type="number"
              min="0"
              max="32"
              required
              value={draft().maxFollowups}
              onInput={(e) =>
                change("maxFollowups", e.currentTarget.valueAsNumber)
              }
            />
          </label>
        </div>
        <MemoryOptions config={draft()} onChange={patch => setDraft(d => ({ ...d, ...patch }))} />
        <Show when={error()}>
          <p class="zp-error" role="alert">
            {error()}
          </p>
        </Show>
        <Show when={commandState.error}>
          <p class="zp-error" role="alert">
            {commandState.error}
          </p>
        </Show>
        <div class="zp-form-actions">
          <Button type="button" onClick={cancel}>
            Cancel
          </Button>
          <Button
            type="submit"
            variant="primary"
            disabled={
              commandState.busy || state.connection.kind !== "connected"
            }
          >
            {commandState.busy
              ? "Saving…"
              : props.existing
                ? "Save changes"
                : "Create Intern"}
          </Button>
        </div>
      </form>
    </div>
  );
}
