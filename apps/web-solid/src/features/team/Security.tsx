// Settings → Workspace → Security (owners and admins): domains, the identity provider and what is required of members.
import { hostedBrowser } from "@/core/auth";
import { writeClipboard } from "@/ui/clipboard";
import { Action, Group, Note, Row } from "@/features/plugins-cloud/ui";
import { state } from "@/core/store";
import { user } from "@/features/plugins-cloud/account";
import { Dialog, IconButton, Toggle } from "@/ui/primitives";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { connected, connectionStatus, domainStatus, requireBlocked, requireDetails, requireStatus, verifiedDomains, type Security, type SecurityDomain } from "./security-model";
import { addDomain, clearSecurityError, continueWithSso, loadSecurity, openSetup, removeDomain, saveSecurity, security, signInWithSso, verifyDomain } from "./security-state";
import { currentWorkspaceName, loadWorkspaceList, selectedId, selectedRow } from "./state";
import { Avatar, Choice } from "./parts";
import "./workspace.css";

type Open = { kind: "domain" } | { kind: "require" } | { kind: "remove"; domain: SecurityDomain } | null;

export function SecuritySection(props: { onAudit: () => void }) {
  const [open, setOpen] = createSignal<Open>(null);
  // Setup and DNS happen in other tabs: read again when this one is looked at.
  const back = () => { if (document.visibilityState === "visible") void loadSecurity(true); };
  // And after a reconnect, which drops an answer that was on its way.
  createEffect(() => state.epoch, () => { void loadSecurity(!!security.data); });
  window.addEventListener("focus", back);
  onCleanup(() => window.removeEventListener("focus", back));
  const close = () => { clearSecurityError(); setOpen(null); };
  // Nothing to show until the first answer, so rows never appear above ones already there.
  return (
    <Show when={security.data || security.error}>
    <Group title="Security">
      <Show when={security.data}>
        {data => (
          <>
            <Row
              title="Domains"
              description="Prove your company owns its email domain. Single sign-on applies to addresses on it."
              action={<Action icon="plus" disabled={!!security.busy} onClick={() => setOpen({ kind: "domain" })}>Add domain</Action>}
            />
            <For each={data().domains} keyed={row => row.id}>
              {row => <Domain row={row()} onRemove={() => setOpen({ kind: "remove", domain: { ...row() } })} />}
            </For>
            <Row
              title="Identity provider"
              description={connectionStatus(data())}
              action={
                <>
                  <Show when={connected(data()) && !data().signedInWithSso}><Action busy={security.busy === "sign-in"} disabled={!!security.busy} onClick={() => void continueWithSso()}>Continue with single sign-on</Action></Show>
                  <Action busy={security.busy === "setup"} disabled={!!security.busy || (!data().connection && !verifiedDomains(data()).length)} onClick={() => void openSetup()}>{data().connection ? "Manage" : "Configure"}</Action>
                </>
              }
            />
            <Row
              title="Require single sign-on"
              description={requireStatus(data(), selectedRow()?.ssoRequired === true)}
              action={<Toggle label="Require single sign-on" checked={data().required} disabled={!!security.busy || !!requireBlocked(data())} onChange={on => (on ? setOpen({ kind: "require" }) : void saveSecurity({ required: false }))} />}
            />
            <Row
              title="Let people on your domains join"
              description={data().autoJoin || verifiedDomains(data()).length ? "Someone new becomes a member the first time they use single sign-on, without an invitation." : "Needs a verified domain."}
              action={<Toggle label="Let people on your domains join" checked={data().autoJoin} disabled={!!security.busy || (!data().autoJoin && !verifiedDomains(data()).length)} onChange={autoJoin => void saveSecurity({ autoJoin })} />}
            />
            <Show when={data().autoJoin}>
              <Row
                title="New people join as"
                description="You can change anyone's role later under Members."
                action={<Choice label="New people join as" value={data().defaultRole} items={[{ value: "member", label: "Member" }, { value: "developer", label: "Developer" }]} disabled={!!security.busy} onChange={defaultRole => void saveSecurity({ defaultRole })} />}
              />
            </Show>
          </>
        )}
      </Show>
      <Row title="Audit log" description="Who signed in and what they changed, kept for a year." action={<Action onClick={() => props.onAudit()}>View</Action>} />
      <Show when={!open() && security.error}>{error => <Note error>{error()} <Show when={!security.data}><button type="button" class="pc-link-button" onClick={() => void loadSecurity()}>Try again</button></Show></Note>}</Show>
      <Show when={open()?.kind === "domain"}><AddDomain onClose={close} /></Show>
      <Show when={open()?.kind === "require" ? security.data : null}>{data => <Require data={data()} onClose={close} />}</Show>
      <Show when={open()?.kind === "remove" ? (open() as { domain: SecurityDomain }).domain : null}>{domain => <Remove domain={domain()} onClose={close} />}</Show>
    </Group>
    </Show>
  );
}

function Domain(props: { row: SecurityDomain; onRemove: () => void }) {
  const verified = () => props.row.state === "verified";
  return (
    <Row
      class="ws-domain"
      title={props.row.domain}
      description={domainStatus(props.row.state)}
      action={
        <>
          <Show when={!verified()}><Action busy={security.busy === "verify" && security.target === props.row.id} disabled={!!security.busy} onClick={() => void verifyDomain(props.row.id)}>Verify</Action></Show>
          <Action aria-label={`Remove ${props.row.domain}`} disabled={!!security.busy} onClick={() => props.onRemove()}>Remove…</Action>
        </>
      }
    >
      <Show when={!verified() && props.row.record}>
        {record => (
          <dl class="ws-details ws-record">
            <div><dt>Type</dt><dd>{record().type}</dd></div>
            <Copyable label="Name" value={record().name} />
            <Copyable label="Value" value={record().value} />
          </dl>
        )}
      </Show>
    </Row>
  );
}

function Copyable(props: { label: string; value: string }) {
  const [copied, setCopied] = createSignal(false);
  const copy = async () => { if (await writeClipboard(props.value)) { setCopied(true); setTimeout(() => setCopied(false), 1500); } };
  return (
    <div>
      <dt>{props.label}</dt>
      <dd>{props.value}</dd>
      <IconButton icon={copied() ? "check" : "copy"} label={`Copy ${props.label.toLowerCase()}`} onClick={() => void copy()} />
    </div>
  );
}

const Failure = () => <Show when={security.error}>{error => <p class="pc-form-error" role="alert">{error()}</p>}</Show>;

function AddDomain(props: { onClose: () => void }) {
  const [name, setName] = createSignal("");
  const submit = async () => { if (name().trim() && !security.busy && await addDomain(name().trim())) props.onClose(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) props.onClose(); }}
      title="Add a domain"
      description="You'll get a DNS record to add where the domain is managed."
      footer={<><Action onClick={() => props.onClose()}>Cancel</Action><Action primary busy={security.busy === "domain"} disabled={!name().trim() || !!security.busy} onClick={() => void submit()}>Add domain</Action></>}
    >
      <div class="pc-form">
        <label class="pc-field">
          <span>Domain</span>
          <input class="field" placeholder="example.com" autocomplete="off" autocapitalize="none" spellcheck="false" autofocus value={name()} onInput={event => setName(event.currentTarget.value)} onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); void submit(); } }} />
          <small>The part after @ in your company's addresses. Add each subdomain you use for email separately.</small>
        </label>
        <Failure />
      </div>
    </Dialog>
  );
}

/** Turning the requirement on can shut people out, so it says exactly who and what still works. */
function Require(props: { data: Security; onClose: () => void }) {
  const submit = async () => { if (await saveSecurity({ required: true })) props.onClose(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) props.onClose(); }}
      title="Require single sign-on?"
      description="Members have to sign in again before they can go on."
      footer={<><Action class="ws-dialog-cancel" disabled={!!security.busy} onClick={() => props.onClose()}>Cancel</Action><Action primary class="ws-dialog-submit" busy={security.busy === "save"} onClick={() => void submit()}>Require single sign-on</Action></>}
    >
      <div class="pc-form ws-dialog-body">
        <ul class="ws-details"><For each={requireDetails(props.data)}>{line => <li>{line}</li>}</For></ul>
        <Failure />
      </div>
    </Dialog>
  );
}

function Remove(props: { domain: SecurityDomain; onClose: () => void }) {
  const last = () => !!security.data?.required && verifiedDomains(security.data).every(name => name === props.domain.domain);
  const submit = async () => { if (await removeDomain(props.domain.id)) props.onClose(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) props.onClose(); }}
      title={`Remove ${props.domain.domain}?`}
      description={last() ? "It's the only verified domain, so single sign-on stops being required and members can sign in any way." : "Single sign-on no longer applies to addresses on it. Members stay in the workspace."}
      footer={<><Action class="ws-dialog-cancel" disabled={!!security.busy} onClick={() => props.onClose()}>Cancel</Action><Action primary class="ws-danger ws-dialog-submit" busy={security.busy === "remove"} onClick={() => void submit()}>Remove domain</Action></>}
    >
      <div class="pc-form ws-dialog-body"><Failure /></div>
    </Dialog>
  );
}

/** In place of the page: this workspace is open, but this session may not use it. */
export function SsoRequired() {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const start = async () => { setBusy(true); setError(await signInWithSso(selectedId() ?? "")); setBusy(false); };
  return (
    <div class="pc-card">
      <div class="ws-blank">
        <Avatar seed={selectedId() ?? ""} name={currentWorkspaceName()} large />
        <strong>{currentWorkspaceName()} requires single sign-on</strong>
        <span>Sign in with your company's identity provider to open its cloud chats and settings. {user()?.email ? `You're signed in as ${user()!.email}.` : ""} {hostedBrowser() ? "" : "Chats on this computer keep working."}</span>
        <Action primary busy={busy()} onClick={() => void start()}>Continue with single sign-on</Action>
        <Show when={error()}>{text => <span role="alert" class="pc-form-error">{text()}</span>}</Show>
      </div>
    </div>
  );
}

/** Reads the workspace list again once the browser finished signing in, so the page opens. */
export function useSsoReturn(pending: () => boolean) {
  createEffect(pending, (now, before) => { if (before && !now) void loadWorkspaceList(); });
}
