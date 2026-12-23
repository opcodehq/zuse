// Settings → Pull requests: the code hosts this computer reads and opens pull requests on. A sign-in belongs
// to the computer, whichever account or workspace is open. Tokens go to the engine once and never come back.
import { type CodeHostKind, hostIcon } from "@/core/code-hosts";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { Icon } from "@/ui/Icon";
import { createSignal, For, Show } from "solid-js";
import { message } from "../data";
import { t } from "../i18n";
import { ActionButton, Card, ErrorStrip, Group, InlineSpinner, Meta, Row, SectionTitle, Select, SettingsDialog } from "../widgets";

interface Connection {
  id: string;
  kind: CodeHostKind;
  name: string;
  address: string;
  account?: string | null;
  source: "token" | "cli";
  error?: string | null;
}

interface Choice {
  value: Exclude<CodeHostKind, "github">;
  label: string;
  /** Where the host is, when it can be somewhere else. */
  address?: { label: string; placeholder: string; required?: boolean };
  access: string;
  tokenPage: (address: string) => string | null;
}

/** The server's web address, once enough of it is typed to link to. */
const server = (typed: string, fallback: string) => {
  const text = typed.trim().replace(/\/+$/, "") || fallback;
  return /^https?:\/\//i.test(text) ? text : `https://${text}`;
};

const CHOICES: Choice[] = [
  {
    value: "gitlab",
    label: "GitLab",
    address: { label: "Server address", placeholder: "gitlab.com" },
    access: "The token needs the api scope.",
    tokenPage: (address) => `${server(address, "gitlab.com")}/-/user_settings/personal_access_tokens?name=Zuse&scopes=api`,
  },
  {
    value: "bitbucket",
    label: "Bitbucket",
    access: "The token needs to read your account, repositories and pipelines, and to read and write pull requests.",
    tokenPage: () => "https://id.atlassian.com/manage-profile/security/api-tokens",
  },
  {
    value: "gitea",
    label: "Gitea or Forgejo",
    address: { label: "Server address", placeholder: "codeberg.org", required: true },
    access: "The token needs to read your user, and to read and write repositories and issues.",
    tokenPage: (address) => (address.trim() ? `${server(address, "")}/user/settings/applications` : null),
  },
  {
    value: "azure",
    label: "Azure DevOps",
    address: { label: "Organization", placeholder: "dev.azure.com/your-organization", required: true },
    access: "The token needs to read and write code, and to read builds and identities.",
    tokenPage: (address) => {
      const typed = address.trim();
      if (!typed) return null;
      return `${server(typed.includes("/") || typed.includes(".") ? typed : `dev.azure.com/${typed}`, "")}/_usersSettings/tokens`;
    },
  },
];

export function CodeHosts() {
  const [connections, setConnections] = createSignal<Connection[] | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [adding, setAdding] = createSignal(false);
  const [removing, setRemoving] = createSignal<string | null>(null);

  const show = (value: { connections: Connection[] }) => {
    setConnections(value.connections);
    setError(null);
  };
  const load = () => rpc.call<{ connections: Connection[] }>(M.GET_CODE_HOSTS, {}).then(show, (e) => setError(message(e)));
  void load();
  onConnected(() => void load());

  const disconnect = (id: string) => {
    setRemoving(id);
    void rpc
      .call<{ connections: Connection[] }>(M.DISCONNECT_CODE_HOST, { id })
      .then(show, (e) => setError(message(e)))
      .finally(() => setRemoving(null));
  };

  return (
    <>
      <SectionTitle title={t("settings-pull_requests", "Pull requests")} description="Where this computer reads and opens pull requests." />
      <div class="st-stack">
        <Group
          id="code-hosts"
          title="Code hosts"
          description="Sign-ins stay on this computer. A host's own command-line tool is used when it is signed in."
          action={<ActionButton onClick={() => setAdding(true)}>Connect</ActionButton>}
        >
          <Show when={error()}>{(text) => <ErrorStrip action={<ActionButton tone="quiet" onClick={() => void load()}>Retry</ActionButton>}>{text()}</ErrorStrip>}</Show>
          <Show when={connections()} fallback={<Show when={!error()}><InlineSpinner label="Checking sign-ins" /></Show>}>
            {(list) => (
              <Card>
                <For each={list()}>
                  {(row) => (
                    <Row
                      title={<span class="st-host"><Icon name={hostIcon(row.kind)} size={16} />{row.name}</span>}
                      description={
                        <Meta
                          parts={[
                            row.address,
                            row.account ? `Signed in as ${row.account}` : !row.error && "Signed in",
                            row.source === "cli" && !row.error && "From its command-line tool",
                            row.error && <span class="st-host-error" role="alert">{row.error}</span>,
                          ]}
                        />
                      }
                    >
                      <Show when={row.source === "token"}>
                        <ActionButton tone="quiet" aria-label={`Disconnect ${row.address}`} disabled={removing() === row.id} onClick={() => disconnect(row.id)}>Disconnect</ActionButton>
                      </Show>
                    </Row>
                  )}
                </For>
              </Card>
            )}
          </Show>
        </Group>
      </div>
      <Show when={adding()}>
        <ConnectDialog
          onClose={() => setAdding(false)}
          onConnected={(value) => {
            show(value);
            setAdding(false);
          }}
        />
      </Show>
    </>
  );
}

function ConnectDialog(props: { onClose: () => void; onConnected: (value: { connections: Connection[] }) => void }) {
  const [kind, setKind] = createSignal<Choice["value"]>("gitlab");
  const [address, setAddress] = createSignal("");
  const [username, setUsername] = createSignal("");
  const [token, setToken] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const choice = () => CHOICES.find((c) => c.value === kind())!;
  const ready = () => !!token().trim() && (!choice().address?.required || !!address().trim());

  const connect = (event: Event) => {
    event.preventDefault();
    if (busy() || !ready()) return;
    setBusy(true);
    setError(null);
    void rpc
      .call<{ connections: Connection[] }>(M.CONNECT_CODE_HOST, { kind: kind(), address: address().trim(), username: username().trim(), token: token().trim() })
      .then(props.onConnected, (e) => setError(message(e)))
      .finally(() => setBusy(false));
  };

  return (
    <SettingsDialog open onClose={() => !busy() && props.onClose()} title="Connect a code host">
      <form class="st-host-form" onSubmit={connect}>
        <div class="ie-field">
          <span class="ie-label">Host</span>
          <Select
            label="Host"
            value={kind()}
            options={CHOICES}
            disabled={busy()}
            onChange={(next) => {
              setKind(next);
              setAddress("");
              setError(null);
            }}
          />
        </div>
        <Show when={choice().address}>
          {(field) => (
            <div class="ie-field">
              <label class="ie-label" for="code-host-address">{field().label}</label>
              <input id="code-host-address" class="ie-input" type="text" spellcheck="false" autocapitalize="off" autocomplete="off" placeholder={field().placeholder} value={address()} onInput={(e) => setAddress(e.currentTarget.value)} />
            </div>
          )}
        </Show>
        <Show when={kind() === "bitbucket"}>
          <div class="ie-field">
            <label class="ie-label" for="code-host-username">Atlassian email</label>
            <input id="code-host-username" class="ie-input" type="text" spellcheck="false" autocapitalize="off" autocomplete="off" value={username()} onInput={(e) => setUsername(e.currentTarget.value)} />
            <span class="ie-hint">Leave empty for a repository, project or workspace access token.</span>
          </div>
        </Show>
        <div class="ie-field">
          <div class="ie-field-head">
            <label class="ie-label" for="code-host-token">Access token</label>
            <Show when={choice().tokenPage(address())}>{(url) => <a class="ie-link" href={url()} target="_blank" rel="noreferrer">Create a token</a>}</Show>
          </div>
          <input id="code-host-token" class="ie-input" type="password" autocomplete="off" spellcheck="false" value={token()} onInput={(e) => setToken(e.currentTarget.value)} />
          <span class="ie-hint">{choice().access}</span>
        </div>
        <Show when={error()}>{(text) => <ErrorStrip>{text()}</ErrorStrip>}</Show>
        <div class="dialog-footer">
          <ActionButton tone="quiet" disabled={busy()} onClick={() => props.onClose()}>Cancel</ActionButton>
          <ActionButton tone="solid" type="submit" disabled={busy() || !ready()}>{busy() ? "Connecting…" : "Connect"}</ActionButton>
        </div>
      </form>
    </SettingsDialog>
  );
}
