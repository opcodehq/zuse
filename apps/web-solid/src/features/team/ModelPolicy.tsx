// The rules for every chat in the workspace: member keys and allowed models.
import { Action, Badge, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { harnessIcon, harnessTint } from "@/ui/harness";
import { Toggle } from "@/ui/primitives";
import { Popover } from "@kobalte/core/popover";
import { createMemo, createSignal, For, Show } from "solid-js";
import { canManage } from "./model";
import { allowEveryModel, groups, loadCatalog, models, policyDirty, resetPolicy, savePolicy, setAllowPersonal, toggleModel } from "./models-state";
import { allowedSummary, modelLabel, unlisted } from "./routing";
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

function ModelPicker() {
  let search: HTMLInputElement | undefined;
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const all = createMemo(groups);
  const rows = createMemo(() => {
    const wanted = query().trim().toLowerCase();
    const other = unlisted(all(), models.allowed).map(id => ({ id, label: id }));
    return [...all(), { provider: "", name: "Other", models: other }]
      .map(group => ({ ...group, models: group.models.filter(model => `${model.id} ${model.label}`.toLowerCase().includes(wanted)) }))
      .filter(group => group.models.length);
  });
  const move = (event: KeyboardEvent & { currentTarget: HTMLElement }) => {
    const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const buttons = [...event.currentTarget.querySelectorAll<HTMLButtonElement>(".model-select-row")];
    buttons[(buttons.indexOf(document.activeElement as HTMLButtonElement) + step + buttons.length) % buttons.length]?.focus();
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
        <Popover.Content class="model-select-popover ws-models" aria-label="Allowed models" onOpenAutoFocus={event => { event.preventDefault(); requestAnimationFrame(() => search?.focus()); }}>
          <div class="model-select-body">
            <label class="model-select-search"><Icon name="magnifer" size={14} /><input ref={search} aria-label="Search models" placeholder="Search models" value={query()} onInput={event => setQuery(event.currentTarget.value)} /></label>
            <div class="model-select-list" onKeyDown={move}>
              <Show when={!query().trim()}>
                <button type="button" class="model-select-row ws-every" aria-pressed={models.allowed.length ? "false" : "true"} onClick={() => { allowEveryModel(); setOpen(false); }}>
                  <span>Every model<small>Including new ones as they arrive</small></span><Show when={!models.allowed.length}><Icon name="check" size={13} /></Show>
                </button>
              </Show>
              <For each={rows()}>
                {group => (
                  <>
                    <div class="model-select-heading"><Show when={group.provider} fallback={<span />}><Icon name={harnessIcon(group.provider, "tool-agent")} size={14} style={{ color: harnessTint(group.provider) }} /></Show><span>{group.name}</span></div>
                    <For each={group.models}>
                      {model => (
                        <button type="button" class="model-select-row" title={model.label === model.id ? undefined : model.id} aria-pressed={models.allowed.includes(model.id) ? "true" : "false"} onClick={() => toggleModel(model.id)}>
                          <span>{model.label}</span><Show when={models.allowed.includes(model.id)}><Icon name="check" size={13} /></Show>
                        </button>
                      )}
                    </For>
                  </>
                )}
              </For>
              <Show when={models.catalogError} fallback={<Show when={!rows().length}><p class="model-select-empty">{query().trim() ? "No models match." : "Models appear once a coding agent is connected."}</p></Show>}>
                {error => <p class="model-select-empty">Couldn't load models. {error()} <button type="button" class="pc-link-button" onClick={() => void loadCatalog()}>Retry</button></p>}
              </Show>
            </div>
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}
