// The Share button of a team's cloud chat and its popover (crates/viewport/src/chat_sharing/render.rs).
import { rpc } from "@/core/connection";
import { managedOff } from "@/core/managed-policy";
import { M } from "@/core/methods";
import { managedText } from "@/features/settings/ManagedLock";
import { Avatar } from "@/features/team/parts";
import { writeClipboard } from "@/ui/clipboard";
import { Icon } from "@/ui/Icon";
import { DropdownMenu } from "@kobalte/core/dropdown-menu";
import { Popover } from "@kobalte/core/popover";
import { createEffect, createSignal, For, Show } from "solid-js";
import { bound, boundReply, errorText, owner, ownerKey } from "../account";
import { ACCESS_OPTIONS, accessLabel, CHANGED_ELSEWHERE, chatLink, isConflict, matchingPeople, personName, policyOf, readSharing, sharingError, sharingUpdate, withGrant, WORKSPACE_CHANGED, WRITE_WARNING, writeShared, type Permission, type Person, type Policy, type Sharing } from "./chat-sharing";

interface Option { value: string; label: string; description: string }
function Select(props: { label: string; value: string; text: string; options: Option[]; disabled: boolean; readOnly: boolean; onChange: (value: string) => void; onRemove?: () => void }) {
  return (
    <Show when={!props.readOnly} fallback={<span class="ct-share-muted">{props.text}</span>}>
      <DropdownMenu placement="bottom-end" gutter={4} modal={false}>
        <DropdownMenu.Trigger class="ct-share-select" aria-label={`${props.label}: ${props.text}`} disabled={props.disabled}><span>{props.text}</span><Icon name="alt-arrow-down" size={12} /></DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content class="cmp-popover cmp-menu" style={{ width: "240px" }}>
            <DropdownMenu.RadioGroup value={props.value} onChange={value => { if (value !== props.value) props.onChange(value); }}>
              <For each={props.options}>{option => (
                <DropdownMenu.RadioItem value={option.value} class="cmp-menu-row" data-tall="true" closeOnSelect>
                  <span class="cmp-menu-text"><span class="cmp-menu-title">{option.label}</span><span class="cmp-menu-desc">{option.description}</span></span>
                  <span class="cmp-menu-check"><DropdownMenu.ItemIndicator><Icon name="check" size={14} /></DropdownMenu.ItemIndicator></span>
                </DropdownMenu.RadioItem>
              )}</For>
            </DropdownMenu.RadioGroup>
            <Show when={props.onRemove}>
              <div class="cmp-menu-sep" />
              <DropdownMenu.Item class="cmp-menu-row" onSelect={() => props.onRemove?.()}><Icon name="close" size={14} /><span class="cmp-menu-title" style={{ "font-weight": 400 }}>Remove access</span></DropdownMenu.Item>
            </Show>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>
    </Show>
  );
}
function PersonName(props: { person: Person }) {
  return (
    <span class="ct-share-person">
      <Avatar seed={props.person.membershipId} name={personName(props.person)} shape="person" />
      <span class="ct-share-who">
        <span>{personName(props.person)}</span>
        <Show when={props.person.displayName?.trim() && props.person.email}><span class="ct-share-muted">{props.person.email}</span></Show>
      </span>
    </span>
  );
}

export function ChatShare(props: { workspaceId: string; chatId: string; shared: boolean }) {
  // Someone who already shared this chat can still stop.
  const withheld = () => managedOff("sharing") && !props.shared;
  const [open, setOpen] = createSignal(false);
  const [data, setData] = createSignal<Sharing | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [note, setNote] = createSignal<string | null>(null);
  const [query, setQuery] = createSignal("");
  const [copied, setCopied] = createSignal(false);
  let asked = 0;
  const clear = () => { asked++; setData(null); setBusy(false); setError(null); setNote(null); setQuery(""); };
  // Another chat or account retires what was read.
  createEffect(() => `${props.workspaceId}|${ownerKey(owner())}`, () => { clear(); setOpen(false); }, { defer: true });

  const send = async (policy: Policy | null) => {
    const who = owner();
    const workspaceId = props.workspaceId;
    const current = data();
    if (!who?.organizationId || (policy && !current)) return;
    const mine = ++asked;
    setBusy(true);
    setError(null);
    try {
      const reply = policy && current
        ? await rpc.call(M.CLOUD_CHAT_SHARING_UPDATE, bound(who, { workspaceId, ...sharingUpdate(current, policy) }))
        : await rpc.call(M.CLOUD_CHAT_SHARING, bound(who, { workspaceId }));
      if (mine !== asked) return;
      const next = boundReply(reply, who) ? readSharing(reply.data, workspaceId) : WORKSPACE_CHANGED;
      setBusy(false);
      if (typeof next === "string") return void setError(next);
      setData(next);
      if (policy) setQuery("");
    } catch (cause) {
      if (mine !== asked) return;
      setBusy(false);
      const text = errorText(cause);
      if (policy && isConflict(text)) { setNote(CHANGED_ELSEWHERE); return void send(null); }
      setError(sharingError(text));
    }
  };
  const change = (policy: Policy) => { if (busy() || data()?.canManage !== true) return; setNote(null); void send(policy); };
  const onOpenChange = (next: boolean) => {
    setOpen(next);
    // Someone else may have changed it since.
    if (next) { clear(); void send(null); }
  };
  const everyone = () => `Everyone at ${data()?.workspaceName?.trim() || "your workspace"}`;
  const copy = async () => {
    if (!(await writeClipboard(chatLink(props.chatId, props.workspaceId)))) return;
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  };
  return (
    <Popover open={open()} onOpenChange={onOpenChange} placement="bottom-end" gutter={6}>
      <Popover.Trigger class="ct-share" disabled={withheld()} title={withheld() ? managedText() : undefined}><Icon name="tool-agent" size={14} />Share</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class="cmp-popover ct-share-panel" aria-label="Share">
          <div class="ct-share-head"><strong>Share</strong><Show when={busy() && data()}><span class="ct-share-muted" role="status">Saving</span></Show></div>
          <Show when={data()} fallback={
            <div class="ct-share-row">
              <Show when={error()} fallback={<span class="ct-share-muted" role="status">Loading…</span>}>
                <span class="ct-share-error" role="alert">{error()}</span>
                <button type="button" class="cmp-text-action" onClick={() => void send(null)}>Retry</button>
              </Show>
            </div>
          }>
            {policy => {
              const manage = () => policy().canManage === true;
              const matches = () => matchingPeople(policy(), query());
              return <>
                <Show when={manage()} fallback={
                  <div class="ct-share-row"><span class="ct-share-pill">{policy().yourPermission === "edit" ? "You can write" : "You can read"}</span><Show when={personName(policy().creator)}>{name => <span class="ct-share-muted">Shared by {name()}</span>}</Show></div>
                }>
                  <input class="ct-share-search" value={query()} placeholder={policy().candidates?.length ? "Add people" : "No people to add"} aria-label="Add people" onInput={event => setQuery(event.currentTarget.value)} />
                  <Show when={query().trim()}>
                    <For each={matches()} fallback={<div class="ct-share-row ct-share-muted">No matching people in this workspace</div>}>{person => (
                      <button type="button" class="ct-share-row ct-share-add" disabled={busy()} onClick={() => change(withGrant(policyOf(policy()), person.membershipId, "view"))}><PersonName person={person} /><span class="ct-share-muted">Add</span></button>
                    )}</For>
                  </Show>
                </Show>
                <div class="ct-share-heading">People with access</div>
                <Show when={policy().creator}>{creator => <div class="ct-share-row"><PersonName person={creator()} /><span class="ct-share-muted">Owner</span></div>}</Show>
                <For each={policy().grants}>{grant => (
                  <div class="ct-share-row">
                    <PersonName person={grant} />
                    <Select label={`Access for ${personName(grant)}`} value={grant.permission} text={accessLabel(grant.permission)} options={ACCESS_OPTIONS} disabled={busy()} readOnly={!manage()}
                      onChange={value => change(withGrant(policyOf(policy()), grant.membershipId, value as Permission))} onRemove={() => change(withGrant(policyOf(policy()), grant.membershipId, null))} />
                  </div>
                )}</For>
                <div class="cmp-menu-sep" />
                <div class="ct-share-heading">General access</div>
                <div class="ct-share-row">
                  <Icon name={policy().audience === "organization" ? "globe" : "eye-closed"} size={16} />
                  <span class="ct-share-grow">
                    <Select label="General access" value={policy().audience} text={policy().audience === "organization" ? everyone() : "Only people added"} disabled={busy()} readOnly={!manage()}
                      options={[{ value: "private", label: "Only people added", description: "Nobody else sees it." }, { value: "organization", label: everyone(), description: "Everyone in the workspace." }]}
                      onChange={value => change({ ...policyOf(policy()), audience: value as Policy["audience"] })} />
                  </span>
                  <Show when={policy().audience === "organization"}>
                    <Select label="Everyone's access" value={policy().permission} text={accessLabel(policy().permission)} options={ACCESS_OPTIONS} disabled={busy()} readOnly={!manage()} onChange={value => change({ ...policyOf(policy()), permission: value as Permission })} />
                  </Show>
                </div>
                <Show when={manage() && writeShared(policy())}><p class="ct-share-note" role="status"><Icon name="danger-triangle" size={12} />{WRITE_WARNING}</p></Show>
                <Show when={error() ?? note()}>{text => <p class={["ct-share-note", { "ct-share-error": !!error() }]} role={error() ? "alert" : "status"}>{text()}</p>}</Show>
              </>;
            }}
          </Show>
          <div class="cmp-menu-sep" />
          <button type="button" class="cmp-menu-row" onClick={() => void copy()}><Icon name={copied() ? "check" : "copy"} size={14} /><span class="cmp-menu-title" style={{ "font-weight": 400 }}>{copied() ? "Copied" : "Copy link"}</span></button>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  );
}
