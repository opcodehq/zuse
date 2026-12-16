// Settings → AI subscriptions (crates/viewport/src/cloud_repositories/agents.rs): each agent's accounts, and for
// admins the API keys every member's chats can use. Their order and models are on the Workspace page.
import { BrandMark } from "@/features/composer/assets";
import { canManage } from "@/features/team/model";
import { role } from "@/features/team/state";
import { Icon } from "@/ui/Icon";
import { GlyphSpinner } from "@/ui/loaders";
import { Dialog, IconButton, Menu, type MenuItem, toast } from "@/ui/primitives";
import { createEffect, createSignal, For, Show, untrack } from "solid-js";
import { owner, ownerKey } from "../account";
import { Action, Badge, ConfirmDialog, ErrorStrip, Group, Note, PageTitle, Row, Segmented } from "../ui";
import { accountName, accountStatus, authError, interactive, KEY_PROVIDERS, keyProvider, renewBlocked, renewLabel, shared, verifying } from "./agent-model";
import { AgentDialog, AGENTS, type CloudAgentKind } from "./ConnectDialogs";
import { agentState, cancelAgentLogin, clearAgentError, configureAgent, disconnectAgent, loadAgents, startAgentLogin, type AgentConnection } from "./state";
import "./settings-pages.css";

type Opened = { agent: CloudAgentKind; row: AgentConnection | null; apiKey: boolean };
type SharedKey = { row: AgentConnection | null };

export function AgentAccounts() {
  const [opened, setOpened] = createSignal<Opened | null>(null);
  const [sharedKey, setSharedKey] = createSignal<SharedKey | null>(null);
  const [leaving, setLeaving] = createSignal<AgentConnection | null>(null);
  const load = () => { if (owner()) void loadAgents(); };
  createEffect(() => ownerKey(owner()), key => { setOpened(null); setSharedKey(null); setLeaving(null); if (key) load(); });
  const team = () => !!owner()?.organizationId;
  const admin = () => team() && canManage(role());
  const open = (agent: CloudAgentKind, row: AgentConnection | null = null, apiKey = false) => {
    clearAgentError();
    setOpened({ agent, row, apiKey });
    if (!apiKey && agent.method !== "token" && (!row || interactive(row.method))) void startAgentLogin(agent.id, row?.connectionId ?? null);
  };
  const close = () => { if (agentState.login) void cancelAgentLogin(); clearAgentError(); setOpened(null); };
  const disconnect = async () => {
    const row = leaving();
    if (row && await disconnectAgent(row)) { setLeaving(null); toast(shared(row) ? "Workspace key removed." : "Account disconnected."); }
  };
  return (
    <div class="pc-page">
      <PageTitle title="AI subscriptions" subtitle="Your own subscriptions and keys. Only your cloud chats in this workspace use them." />
      <div class="pc-stack">
        <Group
          title="Coding agents"
          help="Your own subscriptions and keys. Only your cloud chats in this workspace use them, so connect them again in each workspace."
          action={<IconButton icon="refresh" size="sm" label="Refresh accounts" busy={agentState.loading} disabled={agentState.loading} onClick={load} />}
        >
          <For each={AGENTS}>
            {agent => <AgentRows agent={agent} team={team()} onConnect={(row, apiKey) => open(agent, row, apiKey)} onDisconnect={setLeaving} />}
          </For>
          <Show when={!agentState.loaded || (agentState.loading && !agentState.connections.length)}><Note>Loading your accounts…</Note></Show>
        </Group>
        <Show when={team()}><SharedKeys admin={admin()} onEdit={row => { clearAgentError(); setSharedKey({ row }); }} onRemove={setLeaving} /></Show>
        <Show when={!opened() && !sharedKey() && agentState.error}>{error => <ErrorStrip onDismiss={clearAgentError}>{error()}</ErrorStrip>}</Show>
      </div>
      <Show when={opened()}>{item => <AgentDialog agent={item().agent} connectionId={item().row?.connectionId} startWithKey={item().apiKey || item().row?.method === "api-key"} onClose={close} />}</Show>
      <Show when={sharedKey()}>{item => <SharedKeyDialog row={item().row} onClose={() => { clearAgentError(); setSharedKey(null); }} />}</Show>
      <Show when={leaving()}>
        {row => (
          <ConfirmDialog
            title={shared(row()) ? `Remove ${accountName(row())}?` : `Disconnect ${accountName(row())}?`}
            description={shared(row()) ? "Members' chats stop using this key. Running chats that need it will ask for another account." : "Your cloud chats stop using this account. You can connect it again at any time."}
            confirmLabel={shared(row()) ? "Remove" : "Disconnect"}
            busy={agentState.busy === row().agent}
            onConfirm={() => void disconnect()}
            onCancel={() => setLeaving(null)}
          >
            <Show when={agentState.error}>{error => <p class="pc-form-error" role="alert">{error()}</p>}</Show>
          </ConfirmDialog>
        )}
      </Show>
    </div>
  );
}

function AgentRows(props: { agent: CloudAgentKind; team: boolean; onConnect: (row: AgentConnection | null, apiKey?: boolean) => void; onDisconnect: (row: AgentConnection) => void }) {
  const rows = () => agentState.connections.filter(row => row.agent === props.agent.id && !shared(row));
  const add = (): MenuItem[] => [
    { label: "Add another account", icon: "plus", onSelect: () => props.onConnect(null) },
    ...(props.agent.method === "google" ? [] : [{ label: "Use API key", icon: "key-minimalistic", onSelect: () => props.onConnect(null, true) }]),
  ];
  const own = (row: AgentConnection): MenuItem[] => [
    ...(renewBlocked(row, agentState.supports) ? [] : [{ label: renewLabel(row), icon: "restart", onSelect: () => props.onConnect(row) }]),
    { label: "Disconnect", icon: "logout-2", danger: true, onSelect: () => props.onDisconnect(row) },
  ];
  const menu = (label: string, items: () => MenuItem[]) => <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={label} disabled={!!agentState.busy} />} items={items()} />;
  const single = () => (rows().length === 1 ? rows()[0]! : null);
  return (
    <>
      <Row
        class={single() ? "cs-wrap" : undefined}
        title={<span class="cs-mark"><BrandMark harness={props.agent.harness} size={16} />{props.agent.name}</span>}
        description={single() ? <AccountLine row={single()!} team={props.team} /> : rows().length ? `${rows().length} accounts` : props.agent.plan}
        action={
          <Show when={rows().length} fallback={<>
            <Show when={props.agent.method !== "google"}>{menu(`More for ${props.agent.name}`, () => add().slice(1))}</Show>
            <Action primary disabled={!!agentState.busy || !agentState.loaded} aria-label={`Connect ${props.agent.name}`} onClick={() => props.onConnect(null)}>Connect</Action>
          </>}>
            <Show when={single()}>{row => <AccountState row={row()} onRenew={() => props.onConnect(row())} />}</Show>
            {menu(`More for ${props.agent.name}`, () => [...add(), ...(single() ? own(single()!) : [])])}
          </Show>
        }
      />
      <Show when={rows().length > 1}>
        <For each={rows()} keyed={row => row.connectionId}>
          {row => <Row class="cs-sub cs-wrap" title={accountName(row())} description={<AccountLine row={row()} team={props.team} bare />} action={<><AccountState row={row()} onRenew={() => props.onConnect(row())} />{menu(`More for ${accountName(row())}`, () => own(row()))}</>} />}
        </For>
      </Show>
    </>
  );
}

/** Who the account is, and what went wrong with it. */
function AccountLine(props: { row: AgentConnection; team: boolean; bare?: boolean }) {
  const failed = () => !verifying(props.row) && props.row.state !== "connected";
  return (
    <>
      <Show when={!props.bare}><span>{accountName(props.row)}{props.team ? " · You" : ""}</span></Show>
      <Show when={failed() && props.row.errorCode}>{code => <div class="pc-error-text">{authError(code())}</div>}</Show>
      <Show when={failed() && renewBlocked(props.row, agentState.supports)}>{text => <div>{text()}</div>}</Show>
    </>
  );
}

function AccountState(props: { row: AgentConnection; onRenew: () => void }) {
  const status = () => accountStatus(props.row);
  return (
    <>
      <Show when={status().busy} fallback={<Badge tone={status().tone}>{status().label}</Badge>}>
        <span class="cs-inline pc-row-description" role="status"><GlyphSpinner box={13} cell={1.5} decorative />Verifying…</span>
      </Show>
      <Show when={!status().busy && props.row.state !== "connected" && !renewBlocked(props.row, agentState.supports)}>
        <Action disabled={!!agentState.busy} onClick={() => props.onRenew()}>Reconnect</Action>
      </Show>
    </>
  );
}

function SharedKeys(props: { admin: boolean; onEdit: (row: AgentConnection | null) => void; onRemove: (row: AgentConnection) => void }) {
  const rows = () => agentState.connections.filter(shared);
  return (
    <Group
      title="Shared with workspace"
      help={props.admin ? "API keys every member's chats use after their own. Keys stay on the server. Order them and choose their models in Workspace." : "Every member's chats use these after their own. Owners and admins manage them."}
      action={<Show when={props.admin} fallback={<Badge tone="outline">View only</Badge>}><Action icon="plus" disabled={!!agentState.busy} onClick={() => props.onEdit(null)}>Add key</Action></Show>}
    >
      <For each={rows()} keyed={row => row.connectionId} fallback={<Note>No workspace keys yet.</Note>}>
        {row => (
          <Row
            title={<span class="cs-mark"><Icon name="key-minimalistic" size={14} />{row().accountLabel?.trim() || `${keyProvider(row().agent)} key`}</span>}
            description={<>{keyProvider(row().agent)}<Show when={!verifying(row()) && row().state !== "connected"}> · This key was refused. Replace it.</Show></>}
            action={<>
              <AccountState row={row()} onRenew={() => props.onEdit(row())} />
              <Show when={props.admin}>
                <Menu placement="bottom-end" trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`More for ${keyProvider(row().agent)} key`} disabled={!!agentState.busy} />} items={[
                  ...(renewBlocked(row(), agentState.supports) ? [] : [{ label: "Replace key", icon: "key-minimalistic", onSelect: () => props.onEdit(row()) }]),
                  { label: "Remove", icon: "trash-bin-minimalistic", danger: true, onSelect: () => props.onRemove(row()) },
                ]} />
              </Show>
            </>}
          />
        )}
      </For>
    </Group>
  );
}

function SharedKeyDialog(props: { row: AgentConnection | null; onClose: () => void }) {
  const [agent, setAgent] = createSignal<"claude" | "codex" | "grok">(untrack(() => KEY_PROVIDERS.find(item => item.agent === props.row?.agent)?.agent ?? "claude"));
  const [secret, setSecret] = createSignal("");
  const submit = async (event: Event) => {
    event.preventDefault();
    if (await configureAgent(agent(), "api-key", secret(), props.row?.connectionId ?? null, "workspace")) props.onClose();
  };
  return (
    <Dialog open onOpenChange={next => { if (!next) props.onClose(); }} title={props.row ? "Replace workspace key" : `Add a workspace ${keyProvider(agent())} key`} description={props.row ? "The current credential keeps working until the new one is verified." : "Belongs to the workspace. Members' chats use it after their own connections."}>
      <form class="pc-form" onSubmit={event => void submit(event)}>
        <Show when={!props.row}><Segmented label="Provider" value={agent()} onChange={setAgent} items={KEY_PROVIDERS.map(item => ({ value: item.agent, label: item.name }))} /></Show>
        <label class="pc-field"><span>API key</span><input class="field pc-mono" type="password" autocomplete="off" value={secret()} onInput={event => setSecret(event.currentTarget.value)} /></label>
        <Show when={agentState.error}>{error => <p class="pc-form-error" role="alert">{error()}</p>}</Show>
        <div class="cs-end"><Action onClick={() => props.onClose()}>Cancel</Action><Action primary type="submit" busy={!!agentState.busy} disabled={!secret().trim()}>{props.row ? "Verify and replace" : "Verify and add"}</Action></div>
      </form>
    </Dialog>
  );
}
