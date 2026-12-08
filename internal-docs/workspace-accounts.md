# Workspace accounts and negotiated billing

Workspace identifiers are WorkOS organization IDs. The hosted scope header remains
`x-zuse-workspace: organization:<id>`. Local/synced/development remain execution
modes, not tenant identities.

## Implemented boundaries

Hosted authorization recognizes owner, admin, developer, billing, and member.
Owners/admins administer and bill; billing-only memberships cannot read content or
execute. A developer is a member (runs chats, no billing, no member management)
who may also edit the workspace machine recipe, repository environment setup and
shared secrets (`WorkspaceRole::can_edit_environment`, `AccessKind::Environment`).
Owners and admins can assign it; the WorkOS `developer` role slug must be
provisioned before assigning it.
Private task content requires its pinned creator user and membership. Legacy
organization audiences and grants no longer authorize other members, including
admins. Missing creator metadata fails closed. Rejoining with a different
membership does not restore access. Existing organization/user profiles remain.

The workspace API exposes member/invitation management through WorkOS, serializes
role changes with the existing organization advisory lock, and prevents changing
the last owner. WorkOS role slugs must be provisioned before enabling these APIs.
GitHub enrollment/removal cannot independently remove an owner.
App-owned removal permanently deletes the WorkOS membership (`DELETE
/user_management/organization_memberships/:id`), rather than deactivating it:
WorkOS reactivation can preserve the old ID and would otherwise reopen creator
bindings. The durable removal intent permits a missing target or repeated 404 to
finish cleanup without treating an unrelated membership ID as a removal replay.
A later invitation must obtain a new membership ID; it can create new chats but
cannot read chats or reuse seat grants bound to the deleted ID.

Team removal also blocks the old GitHub auto-enrollment record in the same durable
intent transaction. That block prevents automatic re-admission, not an explicit
WorkOS invitation with a new membership ID. Runtime access applies GitHub enrollment
policy only to its matching membership incarnation. Reconciliation never adopts a
newly invited membership into an old GitHub enrollment for future roster-driven
removal. Eligible legacy inactive app-owned member records are deleted before
creating a replacement; inactive directory-managed or privileged records require
explicit administration and are never automatically reactivated.

`GET /v1/workspaces` lists active memberships in enabled pilot or native-registered
workspaces. `POST /v1/workspaces` accepts a name and idempotency key.
`POST /v1/workspaces/default` uses a stable per-user key and creates only when no
active membership exists. WorkOS organization external IDs recover unknown create
outcomes, including a membership created before local registration committed.
The response marks `nativeDefault: true` only for the known per-user default
provisioning receipt and an unambiguous single membership (or a newly created
default). Native first-sign-in onboarding auto-selects only that default, with the
same authenticated user and no selection made meanwhile; it never auto-selects an
arbitrary existing membership. Existing unregistered organizations require explicit operator rollout;
membership alone does not bypass the rollout gate. `GET /v1/workspace/team`
returns role/membership context and administrator-visible roster, invitations and
resource projections. Invitations are serialized and existing pending invitations
are matched by email before a new send, including after an uncertain response.
Regular workspace agreements have no per-seat charge. Pending invitations,
inactive memberships and billing-only roles are excluded from historical financial
reconciliation. Reinvitation cannot reuse an old membership's private access.

Existing ownerless organizations are migrated explicitly, never by automatically
promoting the first administrator who signs in:

```sh
cargo run -p zuse-cloud-api -- workspace-owner-bootstrap \
  --organization org_ID --membership om_ID --expected-role admin \
  --reason 'Explicit approved ownership migration'
```

The operator command checks an active non-directory-managed administrator and an
ownerless roster, journals the exact target/reason, and safely resumes after a
lost WorkOS acknowledgement. Provision the WorkOS `owner` role before running it.

`GET /v1/workspace/resources` and
`POST /v1/workspace/resources/:id/cleanup` expose administrative cleanup separately
from content. Cleanup accepts `action: pause|archive|delete` and `idempotencyKey`.
The response contains only the resource ID, action and acceptance; acceptance is
not proof of physical deletion. Existing durable lifecycle/deletion workers finish
cleanup. Member removal journals an intent before its WorkOS mutation, invalidates
cached runtime membership and admits retained pause. The server recovery loop
rechecks canonical membership and retries provisioning, resuming and running
resources until paused/deleted; absence of a runtime worker does not erase a
pending cleanup. `cleanupPending` identifies resources requiring inspection.
`0070_workspace_memberships.sql` provides provisioning, revocation and owner
bootstrap journals. The runtime must retain access to its writable authority for
physical cleanup. Live WorkOS invitation/provisioning delivery remains unqualified
until exercised with the deployment's actual role configuration.

`POST /v1/workspace/admission` accepts `capability: own-machines|byok`, checks the
active creator-facing workspace membership and delegates paid platform checks to
the billing authority. The response pins workspace, user and membership IDs so
native callers can reject stale admission after an identity switch. This endpoint
does not use machine minutes or model credits for BYO machines/models.

Personal provider credential files, saved CLI slots and local model vaults resolve
against the active **General account** on every operation, using a hashed user
storage path. Account changes fence old handles, cancel model transport and stop
existing sessions. The same user's personal connections remain usable across their
workspaces. Signed-out local/development behavior remains available.

Historical device credentials are never automatically claimed by the first sign-in.
`ListAgentAccounts {"adoptLegacy":true}` explicitly assigns the device credential
store to one General account through an atomic ownership receipt. Another account
cannot adopt it. Import refuses when isolated personal slots already exist rather
than hiding or overwriting either set; those cases require an explicit merge.
Signed-in legacy external CLI execution requires that ownership receipt, since the
CLI may read the device's own credential homes. Zuse's native personal model paths
do not require device import. No automatic environment/home transfer is performed.
Native managed guests retain their existing broker authority.

For selected-workspace own-machine execution (synced or on-device), session admission verifies active workspace
platform/BYOK entitlement through `/v1/workspace/admission`, with captured user and
workspace response checks. This does not add a billing gate to historical unscoped local/development
operation and does not use machine minutes for own-machine execution.

New selected-workspace plugin chat bindings use the engine workspace rather than an independent
plugin preference. Trusted owned historical personal chats retain their exact
personal tenant and record a `legacy_workspace_bindings` compatibility receipt.
Existing bindings for a different organization fail closed and are never silently
relabeled. Personal local MCP servers remain user/device-owned and can serve their
owner's chats in a workspace. There is no automatic Zuse-funded model fallback.

Native workspace model entries use a server-side API-key proxy. The device receives
model metadata and uses its own short-lived account credential; the workspace key
never reaches it. Only fixed provider endpoints are allowed. Requests pin the
workspace, chat root, current membership and chosen connection; replacing or
revoking that connection cannot silently select another key. Membership and key
leases cover both waiting for response headers and streaming. Personal API keys
resolve before workspace API keys. Provider subscriptions and setup tokens remain
personal; API-key setup lets the user explicitly choose personal or workspace
ownership. Workspace connection changes require administrative permission.

Native workspace-key models use the existing connection authority through the
workspace inference proxy. Catalogs expose metadata only; the device sends its
short-lived Zuse account credential and immutable chat root, never receives a
workspace key. New hosted selection lists personal connections first and permits
workspace API-key fallback. Device-code/setup-token subscriptions are created as
personal connections; existing pinned historical identities remain pinned.
The proxy never debits the shared wallet or silently selects funded models.

Native selected profiles include the creator membership incarnation in their
storage path. Legacy selections without a membership receipt open an empty
quarantine until explicit workspace selection. Private RPCs validate current
membership before and after operations, and active private subscriptions renew
that check every five seconds. Removal/reinvitation cannot reopen the old profile;
a transient verification failure blocks content without granting old access.

New chats in resolved organization profiles stamp immutable `workspaceId`,
`creatorUserId` and `creatorMembershipId` provenance in the registry from the
engine profile, never client owner fields. Archive/upsert mutations and snapshot
exports retain the binding. Existing unbound or mismatched organization rows are
quarantined: create/claim collisions cannot assign them a new owner, and document
opening propagates the failure before accessing cached handles or retained files.
Existing unscoped local and development profiles open without a WorkOS membership.

Native composer drafts are retained in membership-qualified profile bins,
including the empty canvas, text, attachment numbering and appshots. Browser
journals use device/profile/tab identities; profile changes clear private
presentation state, queue edit leases, catalog caches and pending response routes.
Generation bindings prevent an old callback or response from populating the new
workspace. Switching does not reassign an already captured execution or funding
source. Uploads capture their original profile and prompt before the picker opens;
a file completing after navigation becomes a recovery copy in only that original
profile's journal, preserving newer drafts instead of silently attaching to them.
Returning to that workspace exposes the recovered copy for review. Browser
storage failure remains visible through the journal's existing error handling;
no upload recovery replays an execution or wallet operation.

## Workspace administration

`0072_workspace_administration.sql` adds application journals for administration
requests, internal audit events and staged closure. Membership
and roles continue to come from WorkOS. The optional database installer includes
this migration without changing deployment configuration.

Owners/admins can rename through `POST /v1/workspace/rename`, providing the expected
current name, an idempotency key and audit reason. Replaying a completed request
cannot roll back a newer rename. `GET /v1/workspace/audit` returns bounded, cursor
paginated workspace events: actor, membership, action, opaque target, reason and
time. It never returns another member's chat title, prompt, transcript or file.
Membership/invitation administration and the new administration controls record
these events. This is the application's audit foundation, not a claim of an
external SIEM integration or immutable third-party retention qualification.

Workspace deletion is a staged owner-only workflow. A preview reports retained
resource/machine counts before an explicit workspace-ID confirmation. The durable
request fences new execution and uploads while preserving billing reads, retained
content authority and administrative cleanup. The worker disables automatic
reload, cancels the platform subscription through the billing adapter, requests
existing resource-deletion jobs, and waits for physical cleanup and financial
liability reconciliation. Unpaid invoices are not forgiven; storage/model/compute
liabilities and late observations remain recoverable. Wallets, customers, receipts
and immutable financial mappings are retained. A workspace reaches `closed` only
when the billing helper reports readiness and no retained resource or machine
remains. The workflow does not cascade-delete WorkOS users, memberships or
financial history. An owner can resume the same reviewed request under fresh
current owner membership proof if the original owner's access changed.
New invitations, membership admissions (including historical seat reconciliation)
and renames serialize on the same database boundary as deletion. A waiting admission rechecks closure before
its remote effect; revocations, removals, retained billing reads and cleanup remain
available.

## Workspace environment, secrets and defaults

`0075_workspace_environment.sql` (optional, installed with the workspace tables)
adds personal secrets, personal skills/instructions and workspace defaults. Code
checks each table and behaves as before when it is absent.

- **Machine recipe.** One per workspace (`cloud_machine_versions`). Owners,
  admins and developers save it; members and billing read it (`canEdit:false`).
  Every save is a new revision; `GET /v1/cloud/machine` returns the last 30 as
  `history` (`byYou`, `restoredFrom`, `summary`). Rollback is
  `PUT /v1/cloud/machine` with `restoreRevision`: the stored recipe of that
  revision is saved again as a new revision (`actor.restoredFrom`); nothing is
  rewritten. Repository environments (`PUT .../environment`) need the same roles
  and report `canEdit`. Personal accounts are unchanged.
- **Personal skills and instructions.** `PUT /v1/cloud/machine` with
  `scope:"personal"` saves the caller's own instructions and skills
  (`zuse_workspace_personal_machine`, versioned per membership; setup scripts
  and files refused). At each enrollment the server merges the chat creator's
  personal part into `machineDelivery` (`merge_personal_delivery`): a personal
  skill replaces a workspace skill with the same name; personal instructions
  follow the workspace's under a "Personal instructions" heading. Precedence is
  repository `AGENTS.md` (in the checkout) > personal > workspace > built-in.
  The runtime needs no change: it writes whatever delivery it receives. Personal
  settings are never built into an image.
- **Secrets.** Shared secrets stay in `zuse_rust_workload_secrets`; saving or
  deleting them needs an environment editor. Personal secrets
  (`zuse_workspace_personal_secrets`, `psecret_…`, sealed with their own
  membership-bound context) are saved with `scope:"personal"` by any
  chat-capable member and listed only to their owner. A new chat binds its
  creator's personal secrets; the runtime grant resolves each shared binding to
  the creator's personal value of the same name when there is one. The creator
  is `request_config.sharingPolicy.creatorMembershipId`, so a teammate with Write
  access sending a message never changes whose secrets are used. Values only
  ever leave the server inside the recipient-sealed grant.
- **Defaults.** `GET/PUT /v1/workspace/defaults` (`newChatSharing:
  private|workspace-view`, `expectedRevision`); the team reply carries
  `defaults`. Owners/admins change it (audited). Creation stamps
  `sharingPolicy.audience:"organization"`, `permission:"view"` when the workspace
  chose `workspace-view`; otherwise private.
- **Share warning.** The Share popover warns the creator whenever someone has
  Write access, because writing runs on the creator's computer with the
  creator's personal secrets and connections.

## Negotiated agreement operations

Apply the reviewed optional schema through the existing installer:

```sh
python3 infra/cloud/database.py --environment staging apply-brokeboy
```

This includes `0069_workspace_agreements.sql`. It does not move financial balances,
enroll accounts, change subscriptions, or activate a deployment. All existing
billing writer fences and explicit native enrollment requirements still apply.

Publish a reviewed **private** native plan with the negotiated price and grant.
Use the existing catalog publisher; include the complete intended catalog rather
than blindly replacing existing plans with the example. The negotiated catalog and
assignment examples are in `infra/cloud/workspace-agreement*.example.json`.
The $30 example is illustrative, not a built-in partner price.

Platform price and included credits are independent. Zero included credits may use
an empty item list. Plans must not introduce another wallet, pooled grant, or
Stripe compute meter. Nonstandard plans must set `public:false`.

```sh
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms /path/to/reviewed-assignment.json
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms /path/to/reviewed-assignment.json --apply
```

Without `--apply`, assignment is preview-only. A write requires expected revision,
effective date, stable idempotency key and an audit reason. Plan terms are immutable
per plan ID. Changed terms require a new plan ID. Assignments are append-only;
future effective dates schedule capability selection, and `endsAt` ends admission.
Inspect returns revisions and scheduled assignments. Expired terms remain readable
for billing and inspection.

Assignment previews the canonical processor subscription and proration. Applying
an immediate change uses Brokeboy's durable update operation; scheduling requires
the canonical paid-through date and uses a native processor schedule. A durable
single-intent change journal fences competing operations and reuses the same
processor retry identity after interruption. `endsAt` stops admission and native
maintenance cancels the processor subscription with a stable key.

Native checkout accepts only the workspace's current assigned offer. Historical
clients sending the standard offer resolve to that assigned offer. Another
partner's plan is rejected. Custom agreements permit a constrained Stripe payment/invoice portal only when
`STRIPE_WORKSPACE_PORTAL_CONFIGURATION` names an active configuration whose
subscription-update feature is explicitly disabled. The adapter verifies that
configuration and environment before returning a link. Without a qualified
configuration, custom-plan self-service remains disabled; operator billing access
is preserved.

Paid canonical subscriptions project their pinned price and grant, retaining the
same `zuse-usd` wallet for compute, storage and Zuse-funded inference. New hosted
admission checks agreement capability independently of credit availability. BYO
model accounting does not call the funded inference wallet. Own-machine/BYOK admission for explicitly assigned deals checks canonical paid
platform entitlement and expiry independently of shared-wallet balance. Historical
default local execution receives no new mandatory billing gate.

Billing usage includes workspace and known creator user/membership attribution,
resource category, opaque resource ID, timestamps and cost. Hosted-model reports
also include model identity. Creator attribution is omitted for ambiguous legacy
records; private titles and transcripts are never joined into reports. Role changes remain subject to owner and last-owner safeguards.

## Qualification and rollout

The source implementation includes shared native/browser workspace controls,
workspace-specific native profiles, membership recovery and negotiated workspace subscriptions. Enable deployment capabilities only after qualifying
the relevant real WorkOS, payment, and machine-provider integrations:

- Qualify native first-workspace provisioning and explicit owner bootstrap against
  the deployment's WorkOS role configuration; enroll pre-existing nonpilot workspaces
  explicitly before admitting their resources.
- Qualify the shared General settings workspace switcher, workspace creation,
  invitations, role controls and private resource cleanup in native and browser
  frontends. Billing settings show the assigned price and included machine minutes.
- Qualify processor-backed scheduled/immediate changes and expiry cancellation.
- Qualify the explicit `billing-workspace-cutover` command. It preserves the original
  native financial customer and wallet, atomically rekeys drained host records,
  reverse-routes late native notifications, and rejects old personal writing. Native
  database ciphertext has authenticated key-rewrap hooks, and native GitHub links
  have a fresh installation-admin/epoch-checked handoff that preserves personal
  OAuth. Preview lists missing-key, external object-store/provider handoff,
  undrained command/grant, legacy-format and ambiguous-creator blockers; any blocker
  aborts the entire transaction. See the operator contracts in workspace billing.
- Qualify the explicit provider-login import confirmation and workspace-key
  resolution on each supported harness. Historical personal plugin compatibility
  and single-owner import are implemented. Import refuses to hide already-created
  isolated accounts; merging two populated credential sets is an explicit operator
  task, not an automatic ownership claim.
- Qualify member-removal recovery with interrupted WorkOS responses and each actual
  hosted provider's provisioning/resume lifecycle; durable recovery is implemented.
- Public Stripe webhook/renewal qualification, real WorkOS invitation lifecycle,
  complete native/browser acceptance, staging rollout and production monitoring.

No live payment, membership mutation, deployment, enrollment, or balance migration
is performed by these source changes.

Detailed operator commands and financial handoff invariants are in
[workspace billing](workspace-billing.md). Cutover reuses the wallet and customer records.

## Native profile switching

General-account workspace selection is persisted per signed-in account and is
independent of optional relay/sync authentication. The first-sign-in/restored-account
bootstrap selects only an explicitly confirmed single native default while that
user still has no selection. Existing ambiguous memberships require an explicit
choice, and late bootstrap replies cannot replace a newer choice. Headed clients replace the
foreground engine profile after a successful validated selection. Chats, uploads,
preferences, and tool bindings resolve under the selected organization/user root.
Old profile RPCs and streams are fenced as soon as selection changes. Membership
receipts select an immutable membership-specific profile root. A new membership
cannot reopen the former membership's retained files. Historical profiles without
an authoritative receipt remain quarantined. Private profile reads and streams
require fresh membership validation; offline workspace data stays retained but
cannot be read until authority can be verified. Personal connection management,
workspace selection and billing remain independently accessible.

The native `workspace-runtime-host-v1` host keeps opened profiles alive behind one
public device listener and shared actor authority. Each profile has a private
loopback agent IPC listener. Selecting another workspace changes only foreground
routing and retires its old UI subscriptions; running local sessions and hosted
runs keep their original workspace, credentials and funding. Both headed and
headless entrypoints use this host. Legacy direct EngineRpc callers retain the
older restart/active-session restriction rather than being silently rerouted.

EngineInfo exposes an opaque stable `profileId` and a per-selection
`workspace-runtime-binding:<token>` capability. Native clients attach that captured
value as `_zuseProfile` on requests. The public router rejects absent or stale
bindings on content paths and rejects provided stale bindings on control changes.
Account and billing recovery controls permit an absent binding. Private agent IPC
continues to serve its original profile without adopting foreground routing.
Opened graphs are retained until device-host shutdown; active processes are never
retired just because their workspace is off screen.

The native Rust UI can be type-checked separately from its unchanged WebKit C
helper in the cloud VM. Full Linux desktop execution requires the WebKitGTK 4.1
and JSON-GLib packages described in development.md; a Rust-only check does not
qualify embedded browser rendering.
