// User-configured inference endpoints (Vercel Token Pass, OpenRouter, custom HTTPS, local Ollama).
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { holdsReference } from "@/core/secretReference";
import { startFocus } from "@/ui/primitives";
import { Dialog as KDialog } from "@kobalte/core/dialog";
import { createSignal, For, Show } from "solid-js";
import { message } from "./data";
import { t } from "./i18n";
import { loadHarnesses } from "./providers";
import { ReferenceCheck, referenceRefusal } from "./ReferenceCheck";
import { ActionButton, Card, ErrorStrip, Group, Meta, Row, Switch } from "./widgets";

export type InferenceProtocol = "chat-completions" | "responses" | "messages";

export interface InferenceEndpointModel {
  id: string;
  label: string;
  contextWindowTokens: number;
}

export interface InferenceEndpoint {
  id: string;
  label: string;
  endpoint: string;
  protocol: InferenceProtocol;
  hasKey: boolean;
  /** The saved key is this 1Password reference. */
  secretReference?: string;
  cloudSync: boolean;
  preset?: string;
  models: InferenceEndpointModel[];
}

interface Preset {
  id: string;
  label: string;
  sub: string;
  name: string;
  endpoint: string;
  protocol: InferenceProtocol;
  cloudOk: boolean;
  consoleUrl?: string;
}

const PRESETS: Preset[] = [
  {
    id: "vercel-token-pass",
    label: "Vercel Token Pass",
    sub: "ai-gateway.vercel.sh",
    name: "Vercel Token Pass",
    endpoint: "https://ai-gateway.vercel.sh/v1",
    protocol: "chat-completions",
    cloudOk: true,
    consoleUrl: "https://vercel.com/docs/ai-gateway/token-pass",
  },
  {
    id: "openrouter",
    label: "OpenRouter",
    sub: "openrouter.ai",
    name: "OpenRouter",
    endpoint: "https://openrouter.ai/api/v1",
    protocol: "chat-completions",
    cloudOk: true,
    consoleUrl: "https://openrouter.ai/keys",
  },
  {
    id: "custom",
    label: "Custom URL",
    sub: "OpenAI / Anthropic",
    name: "",
    endpoint: "",
    protocol: "chat-completions",
    cloudOk: true,
  },
  {
    id: "local",
    label: "Local",
    sub: "Ollama / LM Studio",
    name: "Local Ollama",
    endpoint: "http://127.0.0.1:11434/v1",
    protocol: "chat-completions",
    cloudOk: false,
  },
];

const PROTOCOLS: { id: InferenceProtocol; label: string }[] = [
  { id: "chat-completions", label: "OpenAI Chat" },
  { id: "responses", label: "Responses" },
  { id: "messages", label: "Anthropic" },
];

function PresetGlyph(props: { id: string }) {
  return (
    <span class="ie-preset-icon" aria-hidden="true">
      <Show when={props.id === "vercel-token-pass"}>
        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor">
          <path d="M8 2.2L14.8 13.8H1.2L8 2.2Z" />
        </svg>
      </Show>
      <Show when={props.id === "openrouter"}>
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5">
          <circle cx="8" cy="8" r="5.5" />
          <path d="M5.5 8h5M8.5 5.5L11 8l-2.5 2.5" stroke-linecap="round" stroke-linejoin="round" />
        </svg>
      </Show>
      <Show when={props.id === "custom"}>
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5">
          <path d="M6.5 9.5l3-3M5 7.5L3.8 8.7a2.5 2.5 0 003.5 3.5L8.5 11M11 8.5l1.2-1.2a2.5 2.5 0 00-3.5-3.5L7.5 5" stroke-linecap="round" />
        </svg>
      </Show>
      <Show when={props.id === "local"}>
        <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5">
          <rect x="2" y="3" width="12" height="8" rx="1.5" />
          <path d="M5.5 13.5h5M8 11v2.5" stroke-linecap="round" />
        </svg>
      </Show>
    </span>
  );
}

export function InferenceEndpoints() {
  const [endpoints, setEndpoints] = createSignal<InferenceEndpoint[]>([]);
  const [error, setError] = createSignal<string | null>(null);
  const [open, setOpen] = createSignal(false);
  const [editId, setEditId] = createSignal<string | null>(null);
  const [preset, setPreset] = createSignal("vercel-token-pass");
  const [name, setName] = createSignal("Vercel Token Pass");
  const [endpoint, setEndpoint] = createSignal("https://ai-gateway.vercel.sh/v1");
  const [protocol, setProtocol] = createSignal<InferenceProtocol>("chat-completions");
  const [apiKey, setApiKey] = createSignal("");
  const [cloudSync, setCloudSync] = createSignal(true);
  const [advanced, setAdvanced] = createSignal(false);
  const [manualModels, setManualModels] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [formError, setFormError] = createSignal<string | null>(null);

  const load = async () => {
    try {
      const list = (await rpc.call(M.LIST_INFERENCE_ENDPOINTS, {})) as InferenceEndpoint[];
      setEndpoints(Array.isArray(list) ? list : []);
      setError(null);
    } catch (e) {
      setError(message(e));
    }
  };

  void load();
  onConnected(() => void load());

  const currentPreset = () => PRESETS.find((x) => x.id === preset()) ?? PRESETS[0]!;

  const applyPreset = (id: string) => {
    const p = PRESETS.find((x) => x.id === id) ?? PRESETS[0]!;
    setPreset(p.id);
    setName(p.name);
    setEndpoint(p.endpoint);
    setProtocol(p.protocol);
    setCloudSync(p.cloudOk);
    setFormError(null);
  };

  const openAdd = () => {
    setEditId(null);
    setApiKey("");
    setManualModels("");
    setAdvanced(false);
    applyPreset("vercel-token-pass");
    setOpen(true);
  };

  const openEdit = (ep: InferenceEndpoint) => {
    setEditId(ep.id);
    setPreset(ep.preset ?? "custom");
    setName(ep.label);
    setEndpoint(ep.endpoint);
    setProtocol(ep.protocol);
    setApiKey(ep.secretReference ?? "");
    setCloudSync(ep.cloudSync);
    setManualModels(ep.models.map((m) => m.id).join(", "));
    setAdvanced(true);
    setFormError(null);
    setOpen(true);
  };

  const isLocal = () =>
    preset() === "local" ||
    endpoint().trim().startsWith("http://127.0.0.1") ||
    endpoint().trim().startsWith("http://localhost");
  const inOnePassword = () => holdsReference(apiKey());
  const isCustom = () => preset() === "custom" || preset() === "local";

  const save = async () => {
    if (busy()) return;
    const trimmedName = name().trim();
    const trimmedUrl = endpoint().trim();
    const trimmedKey = apiKey().trim();
    if (!trimmedName) {
      setFormError("Enter a name for this endpoint.");
      return;
    }
    if (!trimmedUrl) {
      setFormError("Enter an inference endpoint URL.");
      return;
    }
    if (!editId() && !trimmedKey && !isLocal()) {
      setFormError("Paste an API key first.");
      return;
    }
    const refused = referenceRefusal([trimmedKey]);
    if (refused) {
      setFormError(refused);
      return;
    }
    const models: InferenceEndpointModel[] = manualModels()
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean)
      .map((id) => ({
        id,
        label: id.split("/").pop() || id,
        contextWindowTokens: 128000,
      }));
    setBusy(true);
    setFormError(null);
    try {
      const list = (await rpc.call(M.SAVE_INFERENCE_ENDPOINT, {
        id: editId(),
        label: trimmedName,
        endpoint: trimmedUrl,
        protocol: protocol(),
        apiKey: trimmedKey ? trimmedKey : null,
        cloudSync: cloudSync() && !isLocal() && !inOnePassword(),
        preset: preset(),
        models,
      })) as InferenceEndpoint[];
      setEndpoints(Array.isArray(list) ? list : []);
      setOpen(false);
      void loadHarnesses();
    } catch (e) {
      setFormError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async (id: string) => {
    try {
      const list = (await rpc.call(M.DELETE_INFERENCE_ENDPOINT, { id })) as InferenceEndpoint[];
      setEndpoints(Array.isArray(list) ? list : []);
      void loadHarnesses();
    } catch (e) {
      setError(message(e));
    }
  };

  return (
    <>
      <Group
        id="inference-endpoints"
        title="Inference endpoints"
        description="Run models from Vercel Token Pass, OpenRouter, or your own OpenAI / Anthropic-compatible URL locally and in Zuse Cloud."
        action={
          <ActionButton tone="outlined" onClick={openAdd}>
            Add
          </ActionButton>
        }
      >
        <Show when={error()}>{(text) => <ErrorStrip>{text()}</ErrorStrip>}</Show>
        <Show when={endpoints().length > 0}>
          <Card>
            <For each={endpoints()}>
              {(ep) => (
                <Row
                  title={ep.label}
                  description={
                    <Meta
                      parts={[
                        <span class="st-mono">{ep.endpoint.replace(/^https?:\/\//, "")}</span>,
                        `${ep.models.length} model${ep.models.length === 1 ? "" : "s"}`,
                        ep.cloudSync ? "Local & Cloud" : "Local only",
                      ]}
                    />
                  }
                >
                  <ActionButton tone="quiet" onClick={() => openEdit(ep)}>Edit</ActionButton>
                  <ActionButton tone="quiet" onClick={() => void remove(ep.id)}>Remove</ActionButton>
                </Row>
              )}
            </For>
          </Card>
        </Show>
      </Group>

      <KDialog open={open()} onOpenChange={(next) => !next && !busy() && setOpen(false)}>
        <KDialog.Portal>
          <KDialog.Overlay class="dialog-overlay" />
          <KDialog.Content class="dialog ie-dialog" onOpenAutoFocus={startFocus}>
            <div class="ie-head">
              <div>
                <KDialog.Title as="h2">
                  {editId() ? "Edit inference endpoint" : "Add inference endpoint"}
                </KDialog.Title>
                <KDialog.Description as="p">
                  Use your own API key or inference URL locally and in Cloud.
                </KDialog.Description>
              </div>
              <button
                type="button"
                class="ie-close"
                aria-label="Close"
                onClick={() => !busy() && setOpen(false)}
              >
                <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6">
                  <path d="M4 4l8 8M12 4l-8 8" stroke-linecap="round" />
                </svg>
              </button>
            </div>

            <div class="ie-body">
              <div class="ie-presets" role="radiogroup" aria-label="Provider">
                <For each={PRESETS}>
                  {(p) => (
                    <button
                      type="button"
                      role="radio"
                      class="ie-preset"
                      aria-checked={preset() === p.id ? "true" : "false"}
                      onClick={() => applyPreset(p.id)}
                    >
                      <PresetGlyph id={p.id} />
                      <span class="ie-preset-text">
                        <span class="ie-preset-name">{p.label}</span>
                        <span class="ie-preset-sub">{p.sub}</span>
                      </span>
                    </button>
                  )}
                </For>
              </div>

              <Show when={isCustom() || advanced()}>
                <div class="ie-field">
                  <label class="ie-label">Name</label>
                  <input
                    class="ie-input"
                    type="text"
                    value={name()}
                    placeholder="Company Gateway"
                    onInput={(e) => setName(e.currentTarget.value)}
                  />
                </div>
                <div class="ie-field">
                  <label class="ie-label">Endpoint URL</label>
                  <input
                    class="ie-input"
                    data-mono="true"
                    type="url"
                    spellcheck="false"
                    value={endpoint()}
                    placeholder="https://ai-gateway.vercel.sh/v1"
                    onInput={(e) => setEndpoint(e.currentTarget.value)}
                  />
                </div>
              </Show>

              <Show when={!isLocal()}>
                <div class="ie-field">
                  <div class="ie-field-head">
                    <label class="ie-label">
                      {editId() ? "API key (blank keeps saved key)" : "API key"}
                    </label>
                    <Show when={currentPreset().consoleUrl}>
                      {(url) => (
                        <a class="ie-link" href={url()} target="_blank" rel="noreferrer">
                          Get a key ↗
                        </a>
                      )}
                    </Show>
                  </div>
                  <input
                    class="ie-input"
                    data-mono="true"
                    type={inOnePassword() ? "text" : "password"}
                    autocomplete="off"
                    spellcheck="false"
                    value={apiKey()}
                    placeholder="Paste an API key or a 1Password reference"
                    onInput={(e) => setApiKey(e.currentTarget.value)}
                  />
                  <ReferenceCheck values={[apiKey()]} />
                  <Show when={!isCustom() && !advanced()}>
                    <span class="ie-hint">
                      Models are fetched automatically from <span class="st-mono">{currentPreset().sub}</span>.
                    </span>
                  </Show>
                </div>
              </Show>

              <Show when={advanced()}>
                <div class="ie-field">
                  <label class="ie-label">Protocol</label>
                  <div class="st-segmented" role="radiogroup" aria-label="Wire protocol">
                    <For each={PROTOCOLS}>
                      {(proto) => (
                        <button
                          type="button"
                          role="radio"
                          class="st-segment"
                          aria-checked={protocol() === proto.id ? "true" : "false"}
                          onClick={() => setProtocol(proto.id)}
                        >
                          {proto.label}
                        </button>
                      )}
                    </For>
                  </div>
                </div>
                <div class="ie-field">
                  <label class="ie-label">Manual model IDs (optional)</label>
                  <input
                    class="ie-input"
                    data-mono="true"
                    type="text"
                    spellcheck="false"
                    value={manualModels()}
                    placeholder="Leave empty to auto-fetch from /models"
                    onInput={(e) => setManualModels(e.currentTarget.value)}
                  />
                </div>
              </Show>

              <Show when={!isLocal()}>
                <div class="ie-divider" />
                <div class="ie-toggle-row">
                  <div>
                    <div class="ie-toggle-title">Use in Zuse Cloud</div>
                    <div class="ie-toggle-desc">
                      {inOnePassword()
                        ? t("secrets-reference_local", "1Password references work only on this computer")
                        : "Deliver encrypted key to cloud workspaces"}
                    </div>
                  </div>
                  <Switch checked={cloudSync() && !inOnePassword()} disabled={inOnePassword()} label="Use in Zuse Cloud" onChange={setCloudSync} />
                </div>
              </Show>

              <Show when={formError()}>{(text) => <ErrorStrip>{text()}</ErrorStrip>}</Show>
            </div>

            <div class="ie-foot">
              <button
                type="button"
                class="ie-adv-btn"
                onClick={() => setAdvanced(!advanced())}
              >
                <span>{advanced() ? "▾" : "▸"}</span>
                <span>Advanced</span>
              </button>
              <div class="ie-actions">
                <button
                  type="button"
                  class="ie-btn-ghost"
                  onClick={() => setOpen(false)}
                  disabled={busy()}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  class="ie-btn-primary"
                  onClick={() => void save()}
                  disabled={busy()}
                >
                  {busy() ? "Connecting…" : "Connect"}
                </button>
              </div>
            </div>
          </KDialog.Content>
        </KDialog.Portal>
      </KDialog>
    </>
  );
}
