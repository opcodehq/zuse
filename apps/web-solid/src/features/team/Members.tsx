// Who is in the workspace, and the invitations still open.
import { Action, Badge, Group, Row } from "@/features/plugins-cloud/ui";
import { user } from "@/features/plugins-cloud/account";
import { IconButton, Menu } from "@/ui/primitives";
import { For, Show } from "solid-js";
import { canEditMember, memberName, plural, removal, roleChange, roleDescription } from "./changes";
import { cancelInvitation, previewChange, resendInvitation } from "./manage";
import { canManage, expiryLabel, roleLabel, type SentInvitation } from "./model";
import { Avatar, Blank, RoleMenu } from "./parts";
import { currentWorkspaceName, inviteAgain, respondToInvitation, role, team } from "./state";

const You = () => <span class="ws-you">You</span>;
const count = (text: string) => <span class="ws-count">{text}</span>;

export function Members(props: { onInvite: () => void }) {
  return <Show when={canManage(role())} fallback={<Myself />}><Roster onInvite={() => props.onInvite()} /></Show>;
}

/** Only owners and admins can read the roster. */
function Myself() {
  const name = () => user()?.name || user()?.email || "You";
  return (
    <Group title="Members">
      <Row title={<Person seed={team.team?.membershipId ?? "me"} name={name()} detail={roleDescription(role())} you />} action={<Badge tone="outline">{roleLabel(role())}</Badge>} />
      <div class="pc-note">Owners and admins manage who's in this workspace and what they can do.</div>
    </Group>
  );
}

function Person(props: { seed: string; name: string; detail?: string | null; you?: boolean; invited?: boolean }) {
  return (
    <span class="ws-person">
      <Avatar seed={props.seed} name={props.name} shape={props.invited ? "invited" : "person"} />
      <span class="ws-person-copy"><span class="ws-person-name"><span>{props.name}</span><Show when={props.you}><You /></Show></span><Show when={props.detail}><small>{props.detail}</small></Show></span>
    </span>
  );
}

function Roster(props: { onInvite: () => void }) {
  const members = () => team.team?.members ?? [];
  const waiting = () => (team.team?.invitations ?? []).filter(row => row.state === "pending").length;
  return (
    <Group title="Members" action={count(plural(members().length, "member", "members"))}>
      <For each={members()}>
        {member => {
          const name = () => memberName(member);
          const mine = () => member.id === team.team?.membershipId;
          return (
            <Row
              title={<Person seed={member.id} name={name()} detail={member.email === name() ? null : member.email} you={mine()} />}
              action={
                <Show when={canEditMember(role(), member, team.team?.membershipId)} fallback={<Badge tone="outline">{roleLabel(member.role)}</Badge>}>
                  <RoleMenu
                    name={name()} role={member.role} actor={role()} disabled={!!team.busy}
                    onRole={next => void previewChange(roleChange(member, name(), next))}
                    onRemove={() => void previewChange(removal(member, name(), currentWorkspaceName()))}
                  />
                </Show>
              }
            />
          );
        }}
      </For>
      <Show when={members().length <= 1}>
        <Blank
          title={waiting() ? `Waiting for ${plural(waiting(), "person", "people")} to join` : "It's just you here"}
          body={waiting() ? "They'll appear here once they accept. Invite anyone else you work with." : "Invite teammates to share repositories, agents and billing. They get an email with a link to join."}
          action={{ label: waiting() ? "Invite more" : "Invite people", run: () => props.onInvite() }}
        />
      </Show>
    </Group>
  );
}

/** Invitations this workspace sent that nobody has accepted yet. */
export function SentInvitations(props: { onAgain: () => void }) {
  const open = () => (team.team?.invitations ?? []).filter(row => row.state === "pending" || row.state === "expired");
  // The server marks an invitation expired only when it next looks at it.
  const expired = (row: SentInvitation) => row.state === "expired" || (!!row.expiresAt && Date.parse(row.expiresAt) <= Date.now());
  const detail = (row: SentInvitation) => {
    if (expired(row)) return "This invitation expired before they joined";
    const when = expiryLabel(row.expiresAt);
    return when ? `Invited as Member · ${when}` : "Invited as Member";
  };
  return (
    <Show when={open().length}>
      <Group title="Pending invitations" action={count(`${open().filter(row => row.state === "pending").length} waiting`)}>
        <For each={open()}>
          {row => (
            <Row
              title={<Person seed={row.id} name={row.email} detail={detail(row)} invited />}
              action={
                <Show
                  when={!expired(row)}
                  fallback={<><Badge tone="outline">Expired</Badge><Action disabled={!!team.busy} onClick={() => { props.onAgain(); void inviteAgain(row.email); }}>Invite again</Action></>}
                >
                  <Badge tone="outline">Pending</Badge>
                  <Menu
                    placement="bottom-end"
                    trigger={attrs => <IconButton {...attrs} icon="more-horizontal" label={`Invitation actions for ${row.email}`} disabled={!!team.busy} busy={team.busy === "invitation" && team.target === row.id} />}
                    items={[
                      { label: "Send again", icon: "refresh", onSelect: () => void resendInvitation(row.id, row.email) },
                      { label: "Cancel invitation", icon: "close-circle", danger: true, onSelect: () => void cancelInvitation(row.id, row.email) },
                    ]}
                  />
                </Show>
              }
            />
          )}
        </For>
      </Group>
    </Show>
  );
}

/** Invitations into other people's workspaces. */
export function ReceivedInvitations() {
  return (
    <Show when={team.invitations.length}>
      <Group title="Invitations" action={count(`${team.invitations.length} waiting`)}>
        <For each={team.invitations}>
          {row => {
            const name = () => row.workspaceName || "Workspace";
            const when = () => expiryLabel(row.expiresAt);
            return (
              <Row
                title={<span class="ws-person"><Avatar seed={row.id} name={name()} /><span class="ws-person-copy"><span class="ws-person-name"><span>{name()}</span></span><small>{`${row.inviterName || "a workspace admin"} invited you as ${roleLabel(row.role)}${when() ? ` · ${when()}` : ""}`}</small></span></span>}
                action={
                  <>
                    <Action disabled={!!team.busy} busy={team.busy === "decline" && team.target === row.id} onClick={() => void respondToInvitation(row.id, false)}>Decline</Action>
                    <Action primary disabled={!!team.busy} busy={team.busy === "join" && team.target === row.id} onClick={() => void respondToInvitation(row.id, true)}>Join</Action>
                  </>
                }
              />
            );
          }}
        </For>
      </Group>
    </Show>
  );
}
