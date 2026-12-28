// The rules for every chat in the workspace: member keys and allowed models.
import { Action, Badge, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { harnessIcon, harnessTint } from "@/ui/harness";
import { Toggle } from "@/ui/primitives";
import { Dialog } from "@kobalte/core/dialog";
import { createMemo, createSignal, For, Show } from "solid-js";
import { canManage } from "./model";
import { allowEveryModel, groups, loadCatalog, models, noModels, policyDirty, resetPolicy, savePolicy, setAllowPersonal, toggleModels } from "./models-state";
import { allowedCount, allowedSummary, modelLabel, shownGroups, type ModelGroup } from "./routing";
import { role } from "./state";
import "@/features/extras/extras.css";
import "@/ui/model-select.css";
import "./workspace.css";

export function PolicySection() {
  const admin = () => canManage(role());
  return (
    <Show when={models.policy} fallback={<Show when={models.policyError}>{error => <Group title="Workspace policy"><Note error>{error()}</Note></Group>}</Show>}>
      {policy => (
        <Group title="Workspace policy" help={admin() ? "Rules for every chat in this workspace." : "Rules for every chat in this workspace, set by owners and admins."}>
          <Row
            title="Members can use their own API keys"
            description="When off, every chat runs on workspace connections. Subscriptions stay personal."
            action={
              <Show when={admin()} fallback={<Badge tone={policy().allowPersonalKeys ? "ok" : "outline"}>{policy().allowPersonalKeys ? "On" : "Off"}</Badge>}>
                <Toggle label="Members can use their own API keys" checked={models.allowPersonal} disabled={models.policyBusy} onChange={setAllowPersonal} />
              </Show>
            }
          />
          <Show
            when={admin()}
            fallback={<Row title="Allowed models" description={policy().allowedModels.length ? policy().allowedModels.map(id => modelLabel(groups(), id)).join(", ") : "Every model"} />}
          >
            <Row title="Allowed models" description="Applies to every connection, subscriptions included. Every model stays allowed until you pick some." action={<ModelPicker />} />
          </Show>
          <Show when={models.policyError}>{error => <Note error>{error()}</Note>}</Show>
          <Show when={admin() && policyDirty()}>
            <div class="pc-row-tail ws-save"><Action disabled={models.policyBusy} onClick={resetPolicy}>Reset</Action><Action primary busy={models.policyBusy} disabled={noModels()} onClick={() => void savePolicy()}>Save</Action></div>
          </Show>
        </Group>
      )}
    </Show>
  );
}

/** While every model is allowed each shows a quiet check, since nothing was picked one by one. */
function Check(props: { on: boolean; every?: boolean }) {
  return <span class="ws-pick-check" data-state={props.on ? "on" : props.every ? "every" : "off"} aria-hidden="true"><Show when={props.on || props.every}><Icon name="check" size={11} /></Show></span>;
}

/** The app's centred palette, with a checkbox per model grouped by who runs it. */
function ModelPicker() {
  let search: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const all = createMemo(groups);
  const rows = createMemo(() => shownGroups(all(), models.allowed, query()));
  const every = () => models.everyModel;
  const summary = () => (noModels() ? "Choose models" : allowedSummary(all(), models.allowed));
  const on = (id: string) => models.allowed.includes(id);
  const count = (group: ModelGroup) => group.models.filter(model => on(model.id)).length;
  const whole = (group: ModelGroup) => count(group) === group.models.length;
  // The arrows walk the search field and every row; Enter in the field takes the first model found.
  const keys = (event: KeyboardEvent) => {
    const buttons = [...(list?.querySelectorAll<HTMLButtonElement>(".ws-pick") ?? [])];
    if (event.key === "Enter" && event.target === search) {
      event.preventDefault();
      if (query().trim()) list?.querySelector<HTMLButtonElement>(".ws-pick-model")?.click();
      return;
    }
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!step || !buttons.length) return;
    event.preventDefault();
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = at < 0 ? (step > 0 ? 0 : buttons.length - 1) : at + step;
    (buttons[next] ?? search)?.focus();
  };
  return (
    <Dialog open={open()} onOpenChange={next => { setOpen(next); setQuery(""); if (next) void loadCatalog(); }}>
      <Dialog.Trigger class="model-select-trigger ws-models-trigger" aria-label={`Allowed models: ${summary()}`} disabled={models.policyBusy}>
        <span>{summary()}</span><Icon name="alt-arrow-down" size={12} />
      </Dialog.Trigger>
      <Dialog.Portal>
        <div class="x-scrim">
          <Dialog.Content class="x-palette ws-models" aria-label="Allowed models" onKeyDown={keys} onOpenAutoFocus={event => { event.preventDefault(); requestAnimationFrame(() => search?.focus()); }}>
            <label class="x-palette-head">
              <span class="x-palette-glyph"><Icon name="magnifer" size={16} /></span>
              <input ref={search} class="x-palette-input" aria-label="Search models" placeholder="Search models" spellcheck="false" autocomplete="off" value={query()} onInput={event => setQuery(event.currentTarget.value)} />
            </label>
            <div class="x-palette-panel">
              <div class="x-palette-list ws-pick-list" ref={list}>
                <Show when={!query().trim()}>
                  <button type="button" class="ws-pick" role="checkbox" aria-label="Every model" aria-checked={every() ? "true" : "false"} onClick={allowEveryModel}>
                    <Check on={every()} /><span class="ws-pick-name">Every model</span><small>New models included</small>
                  </button>
                </Show>
                <For each={rows()} keyed={group => group.provider}>
                  {group => (
                    <div class="ws-pick-group" role="group" aria-label={group().name}>
                      <button type="button" class="ws-pick ws-pick-head" role="checkbox" aria-checked={whole(group()) ? "true" : count(group()) ? "mixed" : "false"} aria-label={`All ${group().name} models`} onClick={() => toggleModels(group().models.map(model => model.id))}>
                        <span class="ws-pick-icon"><Show when={group().provider}><Icon name={group().provider === "zuse" ? "zuse-logo" : harnessIcon(group().provider, "tool-agent")} size={14} style={{ color: harnessTint(group().provider) }} /></Show></span>
                        <strong class="ws-pick-name">{group().name}</strong><span>{whole(group()) ? "Clear" : "Select all"}</span>
                      </button>
                      <For each={group().models} keyed={model => model.id}>
                        {model => (
                          <button type="button" class="ws-pick ws-pick-model" role="checkbox" aria-label={model().label} aria-checked={every() || on(model().id) ? "true" : "false"} onClick={() => toggleModels([model().id])}>
                            <Check on={on(model().id)} every={every()} /><span class="ws-pick-name">{model().label}</span><Show when={model().label !== model().id}><small>{model().id}</small></Show>
                          </button>
                        )}
                      </For>
                    </div>
                  )}
                </For>
                <Show when={models.catalogError} fallback={<Show when={!rows().length}><p class="ws-pick-empty">{query().trim() ? "No matches" : "Models appear once a coding agent is connected."}</p></Show>}>
                  {error => <p class="ws-pick-empty">Couldn't load models. {error()} <button type="button" class="pc-link-button" onClick={() => void loadCatalog()}>Retry</button></p>}
                </Show>
              </div>
            </div>
            <div class="x-palette-foot">
              <span class="ws-pick-total" aria-live="polite">{noModels() ? "Choose at least one model" : allowedCount(all(), models.allowed)}</span>
              <Action primary onClick={() => setOpen(false)}>Done</Action>
            </div>
          </Dialog.Content>
        </div>
      </Dialog.Portal>
    </Dialog>
  );
}
