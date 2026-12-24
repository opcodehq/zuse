# Workspace accounts

A workspace is a WorkOS organization. Hosted requests name it with the header
`x-zuse-workspace: organization:<id>`; without the header a request is personal.
Local, synced and development are execution modes, not workspaces.

Billing, minutes and agreements are in [workspace billing](workspace-billing.md).
The runtime host that keeps several workspace profiles open is in
[native workspace runtime host](native-workspace-runtime-host.md).

## Roles

| Role      | Chats                   | Members and settings | Machine recipe, setup, shared secrets | Billing |
| --------- | ----------------------- | -------------------- | ------------------------------------- | ------- |
| Owner     | own + shared with them  | yes                  | yes                                   | yes     |
| Admin     | own + shared with them  | yes                  | yes                                   | yes     |
| Developer | own + shared with them  | no                   | yes                                   | no      |
| Member    | own + shared with them  | no                   | no                                    | no      |
| Billing   | none                    | no                   | read only                             | yes     |

`crates/cloud/src/access.rs` is the only place these rules are checked. There is
no admin bypass for chats: an admin who wasn't given access gets 403 like anyone
else. Delete, archive and sharing changes are creator-only. A workspace always has
at least one owner. WorkOS must have the `owner`, `admin`, `developer`, `billing`
and `member` role slugs before these APIs are turned on.

## Chats

A chat in a workspace records its creator's user and membership ID when it is
created, from the engine profile and never from client fields. It is private to
the creator until they share it (`routes/chat_sharing.rs`):

- `view`: chosen members, or the whole workspace, can read it.
- `edit`: they can also send messages. Each message is admitted with the sender's
  identity, shown as "sent by", billed to the sender's minutes, and bridge
  commands from it run only on the sender's own computer.

Access is tied to the membership, not the user. Someone removed and invited back
gets a new membership ID and cannot read their old chats or reuse old grants.
Chats with missing or mismatched creator data fail closed.

Workspace defaults (`GET/PUT /v1/workspace/defaults`) let owners and admins make
new chats start shared with the whole workspace as `view`.

## Creating and joining

Any signed-in user can create a workspace when the server has
`ORGANIZATION_WORKSPACES_ENABLED=true`. `POST /v1/workspaces` takes a name and an
idempotency key. The key derives the WorkOS external ID, so a retry after a lost
response finds the same organization instead of creating a second one. Every
team the user actively belongs to in WorkOS gets a workspace, whether it was
created here or before; there is no organization allow-list. The one gate is
`access::organization_member` (enabled deployment and an active WorkOS
membership), followed by each route's role check, the workspace plan and seats.

New users without a workspace choose to create one or join one; nothing is
created for them automatically.

Invitations go through WorkOS. `POST /v1/workspace/invitations` reuses a pending
invitation for the same email, including after an uncertain response. Signed-in
recipients see their invitations in the app (`GET /v1/workspaces/invitations`,
`.../accept`, `.../decline`) and can also follow the email link. There is no seat
charge on standard plans.

`GET /v1/workspaces` lists the caller's active memberships in registered
workspaces. `GET /v1/workspace/team` returns the caller's role and, for admins,
the roster, invitations and resources.

## Membership changes

Role changes, removal, leaving and account deletion all go through one journal,
`routes/workspace_members/transition.rs`. It:

1. takes the workspace lock and rechecks the request against the current roster,
   refusing to remove or demote the last owner;
2. records the intent before calling WorkOS, so a lost response can be replayed;
3. in one transaction, revokes chat grants, plugin sign-ins, bridge requests and
   session grants, and member limits;
4. queues cleanup of the person's running computers, which a recovery loop retries
   until they are paused or deleted.

Removal deletes the WorkOS membership instead of deactivating it, because WorkOS
can reactivate a membership with its old ID and that would reopen old chats. It
also blocks the person's GitHub auto-enrollment, so they come back only through a
new invitation.

Organizations without an owner are fixed explicitly, never by promoting whoever
signs in first:

```sh
cargo run -p zuse-cloud-api -- workspace-owner-bootstrap \
  --organization org_ID --membership om_ID --expected-role admin \
  --reason 'Approved ownership migration'
```

The command requires an active, non-directory-managed admin and an ownerless
roster, records the target and reason, and is safe to rerun.

## Administration

Owners and admins can:

- rename the workspace (`POST /v1/workspace/rename`, with the expected current
  name and an idempotency key);
- read and export the audit log, and set up single sign-on (both below);
- pause, archive or delete any workspace computer (`GET /v1/workspace/resources`,
  `POST /v1/workspace/resources/:id/cleanup`) without seeing its chat. Accepted
  means queued; the lifecycle workers do the work.

Only owners can delete a workspace. A preview lists the computers and resources
that will go, and the owner confirms with the workspace ID. The request stops new
chats and uploads, turns off automatic top-up, cancels the subscription, deletes
the computers and waits until they are gone and billing is settled. Unpaid
invoices are kept. WorkOS users and financial history are not deleted. Invites,
renames and admissions take the same lock, so none can slip in during deletion.

## Single sign-on

`sso.rs` and `routes/workspace_security.rs`. The workspace is the WorkOS
organization, and WorkOS holds its domains and its connection to the identity
provider. Zuse holds one row per workspace (`zuse_workspace_sso`): is it
required, may people join by it and with which role, and a copy of the verified
domains. It is not tied to a plan.

| Request | Does |
| --- | --- |
| `GET /v1/workspace/security` | domains with their DNS records, the connection, the three settings |
| `PUT /v1/workspace/security` | changes the settings, with the revision the caller read |
| `POST .../domains`, `.../verify`, `.../remove` | WorkOS organization domains |
| `POST .../portal` | an Admin Portal link for the connection. It works for five minutes, so it is made on each click and never stored |

All are for owners and admins. Requiring single sign-on needs a verified domain
and an active connection; turning it off never does.

`sso::enforce` runs on every request about a workspace. A member whose verified
email is on a verified domain needs a session that came through this workspace's
connection, proven as described below. Others get 403 `workspace_sso_required`; the app then signs them in again with
`organization_id` in the authorize URL and refuses another person's session.

**The proof** (`sso::signed_in_through`) comes from the sign-in, never from what
the session says now: a session can move to another workspace, and WorkOS doesn't
say whether its `organization_id` follows. All three must hold:

1. WorkOS lists the session with `auth_method` `sso`.
2. `session.created` reported that this session began in this workspace.
3. The last `authentication.sso_succeeded` of the same person around that time
   went through this workspace's connection.

The two events are kept for a year in `zuse_workspace_sso_sign_ins`. For someone
who signed in seconds ago the API reads the latest events right away. Without
the proof the answer is no, so sessions from before this existed sign in again.
An incomplete answer about the workspace's domains is an error and never saved:
it must not look like "no domains left", which turns the requirement off.

- **Broken connection.** Owners keep membership, administration and billing
  requests without single sign-on, so they can fix it or turn it off. It is
  recorded as `sso.owner_access`. They still can't open cloud chats until they
  choose "Continue with single sign-on" on the identity provider row.
- **Local work** never waits on it: `access_on_own_computer` skips the check, and
  signed-out and personal use have no workspace to check.
- **Members on other domains** sign in as before.
- **Joining.** With "Let people on your domains join", someone new gets the
  chosen role (`member` or `developer`) when they list their workspaces after
  their first single sign-on. People who were removed need an invitation. On a
  plan with seats this adds a seat like any other member.

In the WorkOS dashboard keep just-in-time provisioning off and the other sign-in
methods on: the settings above decide, and owners need another way in.

Not covered: people linked from Slack or Discord and computers that are already
running are not checked again.

## Audit log

`audit.rs`, table `zuse_workspace_audit_events`. A trigger refuses updates, and
deletes of anything younger than a year. Entries are kept for 365 days; the
same loop that copies sign-ins drops older ones.

Recording is one call after the change:

```rust
audit::record(&state, &access, Event::new("workspace.rename").target(id).named(&name)).await;
```

Inside a transaction use `audit::record_on(&mut tx, &access, event)`, so the
change and its entry are saved together. A new action also needs its sentence in
`audit::summary`, and a group in `GROUPS` when no prefix there covers it; a test
checks both. Never put secret values, chat titles or chat content in an entry.

The client name comes from the user agent. The IP address is recorded only when
`ZUSE_CLOUD_CLIENT_IP_HEADER` names the header the proxy in front of the API sets;
unset, it stays empty instead of trusting what a client sends. Slack and Discord
actions have neither. Requests from the hosted web app carry its server's origin,
not the visitor's.

Sign-ins and failures happen at WorkOS. `follow_workspace_security` reads its
events every 30 seconds, one API server at a time, and copies them with the
time, address and browser WorkOS saw. Only sign-ins that concern the workspace
are copied: through its connection, or by an address on one of its verified
domains. A contractor's other sign-ins never reach a client's log.

The list shows a short client name (`audit::client_label`, "Chrome on macOS");
the export has the user agent as it was sent.

`GET /v1/workspace/audit` (`actor`, `action`, `from`, `to`, `before`, `limit`)
and `GET /v1/workspace/audit/export` (the same filters, CSV in pages of 1,000)
are for owners and admins.

## Personal vs workspace

Personal things follow the person into every workspace:

- provider logins, CLI slots and personal API keys, stored per signed-in user;
- personal plugins and local MCP servers;
- personal secrets, skills and instructions (see below).

Old device logins are never claimed automatically. `ListAgentAccounts
{"adoptLegacy":true}` assigns them to one account, and refuses if that account
already has its own logins.

Workspace things belong to the selected workspace: shared model keys, shared
plugins, the machine recipe, repository setup, shared secrets, automations and the
minute pool.

### Model connections

Workspace API keys stay on the server. The device gets model metadata and calls
the workspace model proxy (`runtime/model_proxy.rs`) with its own short-lived
account credential. Each request is pinned to the workspace, chat, current
membership and chosen connection; revoking that connection never falls through to
another key. A chat uses the sender's personal connections first, then the
workspace's. Subscriptions and setup tokens are always personal; an API key can be
added as personal or workspace. Only owners and admins change workspace
connections, and they can turn off members' personal API keys for the workspace.

### Machine recipe, setup and secrets

- **Machine recipe.** One per workspace. Owners, admins and developers save it;
  others read it. Every save is a new version; `GET /v1/cloud/machine` returns the
  last 30. Restoring (`PUT /v1/cloud/machine` with `restoreRevision`) saves that
  version again as the newest.
- **Personal skills and instructions.** Saved with `scope:"personal"`. When a chat
  starts, the creator's are merged into the machine delivery: a personal skill
  replaces a workspace skill with the same name, and personal instructions follow
  the workspace's. Order of precedence: the repository's `AGENTS.md`, then
  personal, then workspace. They are never built into an image.
- **Secrets.** Shared secrets need a recipe editor to change. Any member can save
  personal secrets, which only they can list. A chat gets its creator's personal
  value in place of a shared secret with the same name. Teammates with edit access
  never change whose secrets a chat uses. Values leave the server only inside the
  sealed grant for the computer.

The Share dialog warns the creator before giving edit access, because a teammate's
messages then run with the creator's personal secrets and plugins.

## Switching workspaces on the device

The selected workspace is saved per signed-in account. Each membership has its own
profile directory, so a new membership can't open a former one's files, and old
profiles without a membership record stay locked until the user picks a workspace.
Private reads check membership again, and open subscriptions recheck it every five
seconds. When the membership can't be verified (for example offline), content stays
on disk but is not shown.

Switching changes only what the app shows. Running local sessions and cloud runs
keep their workspace, credentials and billing. Requests carry the profile binding
from `EngineInfo` as `_zuseProfile`; content requests with a stale binding are
rejected. Drafts, attachments and uploads stay with the workspace they started in:
an upload that finishes after a switch is saved as a recovery copy in its original
workspace, never attached to a newer draft.

## Turning it on

The code ships with workspaces off. Before enabling them on a deployment:

- create the WorkOS role slugs listed above;
- run the database installer so migrations 0071–0084 are applied;
- set `ORGANIZATION_WORKSPACES_ENABLED=true` (every team then gets workspaces;
  `ZUSE_CLOUD_ORGANIZATION_IDS` is no longer read);
- test invitations and member removal against the real WorkOS setup, including an
  interrupted response.

Moving an existing personal billing account to a workspace uses the
`billing-workspace-cutover` command described in
[workspace billing](workspace-billing.md).
