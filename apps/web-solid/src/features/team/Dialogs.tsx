// The workspace page's dialogs: confirm a change, invite people, create a workspace.
import { Action } from "@/features/plugins-cloud/ui";
import { Dialog } from "@/ui/primitives";
import { createSignal, For, Show } from "solid-js";
import { confirmed, type Confirmation } from "./changes";
import { InviteComposer, InviteResults, inviteReady } from "./Invite";
import { cancelChange, confirmChange, manage } from "./manage";
import { validEmail } from "./model";
import { createWorkspace, currentWorkspaceName, inviteMore, role, sendInvitations, setTeam, team } from "./state";
import "./workspace.css";

const Failure = () => <Show when={team.error}>{error => <p class="pc-form-error" role="alert">{error()}</p>}</Show>;

export function ChangeDialog() {
  return <Show when={manage.confirm}>{change => <Change change={change()} />}</Show>;
}
function Change(props: { change: Confirmation }) {
  const [typed, setTyped] = createSignal("");
  const busy = () => team.busy !== null;
  const loading = () => !!props.change.loading;
  const ready = () => !loading() && confirmed(props.change, typed());
  const submit = () => { if (ready() && !busy()) void confirmChange(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) cancelChange(); }}
      title={props.change.title}
      description={props.change.message}
      footer={
        <>
          <Action class="ws-dialog-cancel" disabled={busy()} onClick={cancelChange}>Cancel</Action>
          <Action primary class={props.change.destructive ? "ws-danger ws-dialog-submit" : "ws-dialog-submit"} busy={busy()} disabled={!ready()} onClick={submit}>
            {props.change.action}
          </Action>
        </>
      }
    >
      <div class="pc-form ws-dialog-body">
        <Show when={props.change.details.length}>
          <ul class="ws-details">
            <For each={props.change.details}>{line => <li>{line}</li>}</For>
          </ul>
        </Show>
        <Show when={props.change.typeToConfirm}>
          {name => (
            <label class="pc-field">
              <span>Type <strong class="ws-confirm-name">{name()}</strong> to confirm</span>
              <input
                class="field"
                placeholder="Enter workspace name"
                autocomplete="off"
                spellcheck="false"
                autofocus
                value={typed()}
                onInput={event => setTyped(event.currentTarget.value)}
                onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); submit(); } }}
              />
            </label>
          )}
        </Show>
        <Show when={loading()}>
          <p class="ws-hint" role="status">Checking workspace resources…</p>
        </Show>
        <Failure />
      </div>
    </Dialog>
  );
}

export function InviteDialog(props: { onClose: () => void }) {
  const [typed, setTyped] = createSignal("");
  const sending = () => team.busy === "invite";
  const finished = () => team.results.length > 0 && !sending() && !team.chips.length;
  const sent = () => team.results.some(row => row.state === "sent");
  const ready = () => inviteReady(typed());
  const canSend = () => !team.busy && ready().length > 0 && ready().every(validEmail);
  const send = () => {
    if (canSend()) { const text = typed(); setTyped(""); void sendInvitations(text); }
  };
  const close = () => { if (!sending()) inviteMore(); props.onClose(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) close(); }}
      title={!finished() ? `Invite people to ${currentWorkspaceName()}` : sent() ? "Invitations sent" : "No new invitations sent"}
      description={!finished() ? "Teammates share this workspace's repositories, agents and billing. Their chats stay private until they share them." : sent() ? "They'll get an email with a link to join. Pending invitations show under Members until they accept." : "Nobody new was invited. Each address below says why."}
      footer={
        <Show
          when={finished()}
          fallback={<><Action onClick={close}>Cancel</Action><Action primary busy={sending()} disabled={!canSend()} onClick={send}>{ready().length > 1 ? `Send ${ready().length} invitations` : "Send invitation"}</Action></>}
        >
          <Action onClick={inviteMore}>Invite more</Action><Action primary onClick={close}>Done</Action>
        </Show>
      }
    >
      <div class="pc-form">
        <InviteResults />
        <Show when={!finished() && !sending()}>
          <div class="ws-composer"><InviteComposer typed={typed()} onTyped={setTyped} onSubmit={send} /></div>
          <Show when={team.team?.billingRequired === false && role() === "owner"}>
            <p class="ws-hint">If your plan charges per member, a seat is added as each person accepts.</p>
          </Show>
        </Show>
      </div>
    </Dialog>
  );
}

export function CreateDialog(props: { onClose: () => void }) {
  const [name, setName] = createSignal("");
  const close = () => { if (team.busy !== "create") { setTeam(draft => { draft.error = null; }); props.onClose(); } };
  const submit = async () => { if (name().trim() && !team.busy && await createWorkspace(name())) props.onClose(); };
  return (
    <Dialog
      open
      onOpenChange={open => { if (!open) close(); }}
      title="Create a workspace"
      description="A workspace holds your team's repositories, agents and billing. You'll invite people next."
      footer={<><Action onClick={close}>Cancel</Action><Action primary busy={team.busy === "create" || team.busy === "select"} disabled={!name().trim() || !!team.busy} onClick={() => void submit()}>Create workspace</Action></>}
    >
      <div class="pc-form">
        <label class="pc-field">
          <span>Workspace name</span>
          <input class="field" placeholder="Acme Inc." maxlength={64} autocomplete="organization" value={name()} onInput={event => setName(event.currentTarget.value)} onKeyDown={event => { if (event.key === "Enter") { event.preventDefault(); void submit(); } }} />
          <small>Usually your company or team. You can rename it later.</small>
        </label>
        <Failure />
      </div>
    </Dialog>
  );
}
