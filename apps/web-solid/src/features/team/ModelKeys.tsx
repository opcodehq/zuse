// API keys in the order chats try them, and what each serves: the person's own first, then the workspace's, then credits.
import { agentState, loadAgents } from "@/features/plugins-cloud/cloud/state";
import { Action, Badge, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { Icon } from "@/ui/Icon";
import { IconButton, Menu, type MenuItem } from "@/ui/primitives";
import { createEffect, createSignal, For, Show, untrack } from "solid-js";
import { canManage } from "./model";
import { clearKeysError, keys, models, reorderKey, saveRouting } from "./models-state";
import { keyIcon, keyProvider, keySubtitle, PROTOCOLS, type KeyRow, type KeyScope, type Protocol } from "./routing";
import { role } from "./state";
import "./workspace.css";

const keyName = (row: KeyRow) => agentState.connections.find(connection => connection.connectionId === row.connectionId)?.accountLabel?.trim() || `${keyProvider(row.agent)} key`;

export function KeySections() {
  const [editing, setEditing] = createSignal<string | null>(null);
  createEffect(() => models.keys.length > 0 && !agentState.loaded, missing => { if (missing) void loadAgents(); });
  const admin = () => canManage(role());
  return (
    <>
      <Show when={keys("personal").length}>
        <Group title="Your API keys" help="Only your cloud chats in this workspace use these, top to bottom, before the workspace's. Add or replace keys in AI subscriptions.">
          <Keys scope="personal" editable editing={editing()} onEdit={setEditing} />
        </Group>
      </Show>
      <Group
        title="Shared with workspace"
        help={admin() ? "Every member's chats use these after their own, top to bottom. Keys stay on the server." : "Every member's chats use these after their own. Owners and admins manage them."}
        action={<Show when={!admin()}><Badge tone="outline">View only</Badge></Show>}
      >
        <Keys scope="workspace" editable={admin()} editing={editing()} onEdit={setEditing} />
        <Row title={<span class="ws-key"><Icon name="zuse-logo" size={16} />Zuse credits</span>} description="When nothing above covers the model" action={<Badge tone="outline">Always on</Badge>} />
        <Show when={!editing() && models.keysError}>{error => <Note error>{error()}</Note>}</Show>
      </Group>
    </>
  );
}

function Keys(props: { scope: KeyScope; editable: boolean; editing: string | null; onEdit: (id: string | null) => void }) {
  const id = (row: KeyRow) => `${row.owner}:${row.connectionId}`;
  const items = (row: KeyRow, index: number): MenuItem[] => [
    ...(index > 0 ? [{ label: "Move up", icon: "alt-arrow-up", onSelect: () => void reorderKey(props.scope, index, true) }] : []),
    ...(index + 1 < keys(props.scope).length ? [{ label: "Move down", icon: "alt-arrow-down", onSelect: () => void reorderKey(props.scope, index, false) }] : []),
    { label: "Models and gateway", icon: "settings", onSelect: () => { clearKeysError(); props.onEdit(id(row)); } },
  ];
  return (
    <For each={keys(props.scope)} keyed={row => row.connectionId}>
      {(row, index) => (
        <Row
          title={<span class="ws-key"><Icon name={keyIcon(row().agent)} size={16} />{keyName(row())}</span>}
          description={keySubtitle(row())}
          action={<Show when={props.editable}><Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`More for ${keyName(row())}`} disabled={models.keysBusy} busy={models.keysBusy} />} items={items(row(), index())} /></Show>}
        >
          <Show when={props.editable && props.editing === id(row())}><Routing row={row()} onClose={() => props.onEdit(null)} /></Show>
        </Row>
      )}
    </For>
  );
}

function Routing(props: { row: KeyRow; onClose: () => void }) {
  // The fields start from the saved key and then belong to the person editing.
  const [served, setServed] = createSignal(untrack(() => props.row.allowedModels.join(", ")));
  const [endpoint, setEndpoint] = createSignal(untrack(() => props.row.endpoint ?? ""));
  const [protocol, setProtocol] = createSignal<Protocol | "">(untrack(() => props.row.protocol ?? ""));
  const save = async () => { if (await saveRouting(props.row, served(), endpoint(), protocol())) props.onClose(); };
  return (
    <div class="pc-form ws-routing">
      <label class="pc-field">
        <span>Models</span>
        <input class="field" placeholder="Every model the key can run" spellcheck="false" value={served()} onInput={event => setServed(event.currentTarget.value)} />
        <small>Model IDs this connection serves, comma separated. Leave blank to serve every model the key can run.</small>
      </label>
      <label class="pc-field">
        <span>Gateway</span>
        <input class="field" type="url" placeholder="https://gateway.example/v1" spellcheck="false" value={endpoint()} onInput={event => setEndpoint(event.currentTarget.value)} />
        <small>Optional. The gateway receives this connection's own key, so use a dedicated one. HTTPS on port 443; private addresses and redirects are blocked.</small>
      </label>
      <label class="pc-field">
        <span>Protocol</span>
        <select class="field pc-select" value={protocol()} onChange={event => setProtocol(event.currentTarget.value as Protocol | "")}>
          <For each={PROTOCOLS}>{item => <option value={item.value} selected={item.value === protocol()}>{item.label}</option>}</For>
        </select>
        <small>What the gateway speaks. Provider default sends requests straight to the provider.</small>
      </label>
      <Show when={models.keysError}>{error => <p class="pc-form-error" role="alert">{error()}</p>}</Show>
      <div class="ws-save"><Action disabled={models.keysBusy} onClick={() => { clearKeysError(); props.onClose(); }}>Cancel</Action><Action primary busy={models.keysBusy} onClick={() => void save()}>Save</Action></div>
    </div>
  );
}
