// The rules for every chat in the workspace: member keys and allowed models.
import { Action, Badge, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { agentIcon, harnessIcon, harnessTint } from "@/ui/harness";
import { Toggle } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createMemo, createSignal, For, Show } from "solid-js";
import { canManage } from "./model";
import { allowEveryModel, groups, loadCatalog, models, policyDirty, resetPolicy, savePolicy, setAllowPersonal, toggleModels } from "./models-state";
import { allowedCount, allowedSummary, modelLabel, shownGroups, type ModelGroup } from "./routing";
import { role } from "./state";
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
            <div class="pc-row-tail ws-save"><Action disabled={models.policyBusy} onClick={resetPolicy}>Reset</Action><Action primary busy={models.policyBusy} onClick={() => void savePolicy()}>Save</Action></div>
          </Show>
        </Group>
      )}
    </Show>
  );
}

type Mark = "on" | "mixed" | "off";
const ARIA: Record<Mark, "true" | "mixed" | "false"> = { on: "true", mixed: "mixed", off: "false" };

function Check(props: { mark: Mark }) {
  return <span class="ws-pick-check" data-state={props.mark} aria-hidden="true"><Show when={props.mark === "on"}><Icon name="check" size={11} /></Show></span>;
}

function ModelPicker() {
  let search: HTMLInputElement | undefined;
  let list: HTMLDivElement | undefined;
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const all = createMemo(groups);
  const rows = createMemo(() => shownGroups(all(), models.allowed, query()));
  const on = (id: string) => models.allowed.includes(id);
  const count = (group: ModelGroup) => group.models.filter(model => on(model.id)).length;
  const mark = (group: ModelGroup): Mark => (count(group) === 0 ? "off" : count(group) === group.models.length ? "on" : "mixed");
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
    <Popover
      modal={false} open={open()} placement="bottom-end" gutter={4}
      onOpenChange={value => { setOpen(value); if (value) { setQuery(""); if (models.catalogError) void loadCatalog(); } }}
    >
      <Popover.Trigger class="ws-select ws-models-trigger" aria-label={`Allowed models: ${allowedSummary(all(), models.allowed)}`} disabled={models.policyBusy}>
        <span>{allowedSummary(all(), models.allowed)}</span><Icon name="alt-arrow-down" size={12} />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class="model-select-popover ws-models" aria-label="Allowed models" onKeyDown={keys} onOpenAutoFocus={event => { event.preventDefault(); requestAnimationFrame(() => search?.focus()); }}>
          <div class="model-select-body">
            <label class="model-select-search"><Icon name="magnifer" size={14} /><input ref={search} aria-label="Search models" placeholder="Search models" value={query()} onInput={event => setQuery(event.currentTarget.value)} /></label>
            <div class="model-select-list" ref={list}>
              <Show when={!query().trim()}>
                <button type="button" class="ws-pick" aria-pressed={models.allowed.length ? "false" : "true"} onClick={() => { allowEveryModel(); setOpen(false); }}>
                  <strong>Every model</strong><small>Includes new ones</small><Show when={!models.allowed.length}><Icon name="check" size={14} class="ws-pick-every" /></Show>
                </button>
              </Show>
              <For each={rows()} keyed={group => group.provider}>
                {group => (
                  <div class="ws-pick-group" role="group" aria-label={group().name}>
                    <button type="button" class="ws-pick" role="checkbox" aria-checked={ARIA[mark(group())]} aria-label={`All ${group().name} models`} onClick={() => toggleModels(group().models.map(model => model.id))}>
                      <span class="ws-pick-icon"><Show when={group().provider}><Icon name={group().provider === "zuse" ? "zuse-logo" : harnessIcon(group().provider, "tool-agent")} size={14} style={{ color: harnessTint(group().provider) }} /></Show></span>
                      <strong>{group().name}</strong><small class="ws-pick-count">{count(group()) ? `${count(group())} of ${group().models.length}` : group().models.length}</small><Check mark={mark(group())} />
                    </button>
                    <For each={group().models} keyed={model => model.id}>
                      {model => (
                        <button type="button" class="ws-pick ws-pick-model" role="checkbox" title={model().label === model().id ? undefined : model().id} aria-checked={on(model().id) ? "true" : "false"} onClick={() => toggleModels([model().id])}>
                          <span class="ws-pick-icon"><Show when={group().provider === "zuse"}><Icon name={agentIcon("zuse", model().id, "chat-round-line")} size={13} /></Show></span>
                          <span class="ws-pick-name">{model().label}</span><Check mark={on(model().id) ? "on" : "off"} />
                        </button>
                      )}
                    </For>
                  </div>
                )}
              </For>
              <Show when={models.catalogError} fallback={<Show when={!rows().length}><p class="model-select-empty">{query().trim() ? "No models match." : "Models appear once a coding agent is connected."}</p></Show>}>
                {error => <p class="model-select-empty">Couldn't load models. {error()} <button type="button" class="pc-link-button" onClick={() => void loadCatalog()}>Retry</button></p>}
              </Show>
            </div>
            <div class="model-select-footer" aria-live="polite">{allowedCount(all(), models.allowed)}</div>
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}
