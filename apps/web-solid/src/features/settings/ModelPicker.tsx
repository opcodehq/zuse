// One model menu for new-chat defaults and thread naming: models grouped under each enabled agent.
import { ModelSelect } from "@/ui/ModelSelect";
import { hostedBrowser } from "@/core/auth";
import { harnessList as offersFor, modelList, offeredHarnesses } from "@/features/composer/catalog";
import { CLOUD_DEVICE } from "@/features/composer/cloudCatalog";
import { createEffect, createMemo, untrack } from "solid-js";
import { data, harnessList, loadModels } from "./data";
import { descriptorEnabled } from "./harness";

interface Choice {
  key: string;
  harness: string | null;
  model: string | null;
  label: string;
  detail?: string;
  disabled?: boolean;
}
interface Group {
  label: string;
  harness: string | null;
  options: Choice[];
}

export function ModelPicker(props: {
  harness: string | null;
  model: string | null;
  /** Label of the "no specific model" choice; omitted when one must be chosen. */
  noneLabel?: string;
  /** Label for an agent's own default model. */
  agentDefaultLabel?: string;
  onChange: (harness: string | null, model: string | null) => void;
  label: string;
  disabled?: boolean;
  placeholder?: string;
  width?: number;
}) {
  const offered = createMemo(offeredAgents);
  createEffect(() => offered().map(harness => harness.id), ids => {
    if (hostedBrowser()) {
      // The cloud lists come with the workspace, which a page opened straight from a link has not asked for yet.
      if (!ids.length) untrack(() => void offersFor(CLOUD_DEVICE, true));
    } else for (const id of ids) void loadModels(id);
  });

  const groups = createMemo<Group[]>(() => {
    const out: Group[] = [];
    if (props.noneLabel) out.push({ label: "", harness: null, options: [{ key: "none", harness: null, model: null, label: props.noneLabel }] });
    for (const h of offered()) {
      const models = offeredModels(h.id);
      const options: Choice[] = [];
      if (props.agentDefaultLabel) options.push({ key: `${h.id}|`, harness: h.id, model: null, label: props.agentDefaultLabel });
      for (const m of models) options.push({ key: `${h.id}|${m.id}`, harness: h.id, model: m.id, label: m.label || m.id, detail: m.description ?? undefined });
      // The saved choice stays visible even while its catalog is loading or no longer lists it.
      if (props.harness === h.id && props.model && !models.some((m) => m.id === props.model))
        options.push({ key: `${h.id}|${props.model}`, harness: h.id, model: props.model, label: props.model });
      if (!options.length) {
        const error = data.modelErrors[h.id];
        options.push({ key: `${h.id}|?`, harness: h.id, model: null, label: error ? "Models unavailable" : "Loading models…", detail: error, disabled: true });
      }
      out.push({ label: h.name || h.id, harness: h.id, options });
    }
    return out;
  });

  const selectedKey = () => (props.harness ? `${props.harness}|${props.model ?? ""}` : props.noneLabel ? "none" : null);
  return <ModelSelect label={props.label} value={selectedKey() ?? ""} disabled={props.disabled} placeholder={props.placeholder} width={props.width ?? 256}
    options={groups().flatMap(group => group.options.map(option => ({ key: option.key, label: option.label, provider: option.harness ?? "", providerLabel: group.label, description: option.detail, disabled: option.disabled })))}
    onChange={key => { const option = groups().flatMap(group => group.options).find(option => option.key === key); if (option && key !== selectedKey()) props.onChange(option.harness, option.model); }} />;
}

/** Agents that can start a chat right now, for empty states. */
export const offeredAgents = (): { id: string; name?: string }[] => {
  // The hosted app has no computer of its own: the workspace's cloud offers are what a new chat can use.
  if (hostedBrowser()) {
    const list = offersFor(CLOUD_DEVICE);
    return list.status === "ready" ? offeredHarnesses(list.value) : [];
  }
  return harnessList().filter((h) => h.id !== "mock" && descriptorEnabled(h) && h.installed !== false);
};

export const offeredModels = (harness: string): { id: string; label: string; description?: string | null }[] => {
  if (!hostedBrowser()) return data.models[harness] ?? [];
  const list = modelList(CLOUD_DEVICE, harness);
  return list.status === "ready" ? list.value : [];
};
