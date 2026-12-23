// Settings → Pull requests: the code hosts this computer reads and opens pull requests on. A sign-in belongs
// to the computer, whichever account or workspace is open. Tokens go to the engine once and never come back.
import { type CodeHostKind, hostIcon } from "@/core/code-hosts";
import { onConnected, rpc } from "@/core/connection";
import { M } from "@/core/methods";
import { createSignal, For, Show } from "solid-js";
import { message } from "../data";
import { t } from "../i18n";
import { ActionButton, Card, ErrorStrip, Group, InlineSpinner, Mark, Meta, SectionTitle, Select, SettingsDialog } from "../widgets";

interface Connection {
  id: string;
  kind: CodeHostKind;
  name: string;
  address: string;
  account?: string | null;
  source: "token" | "cli";
  /** The command-line tool a `cli` sign-in belongs to. */
  tool?: string | null;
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
    access: "Needs the api scope.",
    tokenPage: (address) => `${server(address, "gitlab.com")}/-/user_settings/personal_access_tokens?name=Zuse&scopes=api`,
  },
  {
    value: "bitbucket",
    label: "Bitbucket",
    access: "Needs to read your account, repositories and pipelines, and to write pull requests.",
    tokenPage: () => "https://id.atlassian.com/manage-profile/security/api-tokens",
  },
  {
    value: "gitea",
    label: "Gitea or Forgejo",
    address: { label: "Server address", placeholder: "codeberg.org", required: true },
    access: "Needs to read your user, and to write repositories and issues.",
    tokenPage: (address) => (address.trim() ? `${server(address, "")}/user/settings/applications` : null),
  },
  {
    value: "azure",
    label: "Azure DevOps",
    address: { label: "Organization", placeholder: "dev.azure.com/your-organization", required: true },
    access: "Needs to write code, and to read builds and identities.",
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
      <SectionTitle title={t("native-pull_requests", "Pull requests")} description="Where this computer reads and opens pull requests." />
      <div class="st-stack">
        <Group
          id="code-hosts"
          title="Code hosts"
          description="Signed in on this computer, with a token or the host's own CLI."
          action={<ActionButton onClick={() => setAdding(true)}>Connect</ActionButton>}
        >
          <Show when={error()}>{(text) => <ErrorStrip action={<ActionButton tone="quiet" onClick={() => void load()}>Retry</ActionButton>}>{text()}</ErrorStrip>}</Show>
          <Show when={connections()} fallback={<Show when={!error()}><Card><div class="st-row"><InlineSpinner label="Checking sign-ins" /><span class="st-desc">Checking sign-ins…</span></div></Card></Show>}>
            {(list) => (
              <Show when={list().length}>
                <Card>
                  <For each={list()}>
                    {(row) => (
                      <div class="st-row">
                        <Mark name={hostIcon(row.kind)} />
                        <div class="st-row-text">
                          <div class="st-row-title">{row.name}</div>
                          <Meta
                            parts={[
                              row.address,
                              row.error ? <span class="st-desc" data-tone="danger" role="alert">{row.error}</span> : row.account ? `Signed in as ${row.account}` : "Signed in",
                              row.tool && !row.error && `${row.tool} CLI`,
                            ]}
                          />
                        </div>
                        {/* GitHub signs out where it signed in: with gh, or the GitHub App in the desktop app. */}
                        <Show when={row.source === "token" && row.kind !== "github"}>
                          <div class="st-row-control">
                            <ActionButton tone="quiet" aria-label={`Disconnect ${row.address}`} disabled={removing() === row.id} onClick={() => disconnect(row.id)}>Disconnect</ActionButton>
                          </div>
                        </Show>
                      </div>
                    )}
                  </For>
                </Card>
              </Show>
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

  const connect = () => {
    if (busy() || !ready()) return;
    setBusy(true);
    setError(null);
    void rpc
      .call<{ connections: Connection[] }>(M.CONNECT_CODE_HOST, { kind: kind(), address: address().trim(), username: username().trim(), token: token().trim() })
      .then(props.onConnected, (e) => setError(message(e)))
      .finally(() => setBusy(false));
  };

  return (
    <SettingsDialog
      open
      onClose={() => !busy() && props.onClose()}
      title="Connect a code host"
      footer={
        <>
          <ActionButton tone="quiet" disabled={busy()} onClick={() => props.onClose()}>Cancel</ActionButton>
          <ActionButton tone="solid" disabled={busy() || !ready()} onClick={connect}>{busy() ? "Connecting…" : "Connect"}</ActionButton>
        </>
      }
    >
      <form
        class="st-form"
        onSubmit={(event) => {
          event.preventDefault();
          connect();
        }}
      >
        <label>
          <span class="st-label">Host</span>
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
        </label>
        <Show when={choice().address}>
          {(field) => (
            <label>
              <span class="st-label">{field().label}</span>
              <input id="code-host-address" class="st-field" type="text" spellcheck="false" autocapitalize="off" autocomplete="off" placeholder={field().placeholder} value={address()} onInput={(e) => setAddress(e.currentTarget.value)} />
            </label>
          )}
        </Show>
        <Show when={kind() === "bitbucket"}>
          <label>
            <span class="st-label">Atlassian email</span>
            <input id="code-host-username" class="st-field" type="text" spellcheck="false" autocapitalize="off" autocomplete="off" value={username()} onInput={(e) => setUsername(e.currentTarget.value)} />
            <span class="st-desc">Leave empty for a repository, project or workspace token.</span>
          </label>
        </Show>
        <div class="st-token">
          <label for="code-host-token"><span class="st-label">Access token</span></label>
          <Show when={choice().tokenPage(address())}>{(url) => <a class="st-add-link" href={url()} target="_blank" rel="noreferrer">Create a token</a>}</Show>
          <input id="code-host-token" class="st-field" type="password" autocomplete="off" spellcheck="false" value={token()} onInput={(e) => setToken(e.currentTarget.value)} />
          <span class="st-desc">{choice().access}</span>
        </div>
        <button type="submit" hidden />
      </form>
      <Show when={error()}>{(text) => <div class="st-dialog-error" role="alert">{text()}</div>}</Show>
    </SettingsDialog>
  );
}
