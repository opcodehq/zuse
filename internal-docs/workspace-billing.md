# Workspace billing, agreements and financial identity

A workspace (an organization billing owner) has one subscription. The public
plans are Cloud ($20/month, 33,600 machine minutes) and Cloud Max ($50/month,
84,000 machine minutes), with a $1 first-week trial once per workspace and pay
as you go past the allowance up to the monthly cap. Every member's cloud
computers draw on the workspace's machine minutes; usage stays attributed to
the member who created each computer (Usage → Team).

Plan changes, checkout, the pay-as-you-go cap, member limits and clearing
usage holds need billing access: the owner, admin and billing roles. Any other
role, including roles added later, has no billing permission.

Workspace ownership does not change a processor customer or a Brokeboy financial
identity. Negotiated platform price and included machine minutes are
independent. A zero-minute partner subscription can authorize own-machine BYOK
without hosted compute. Zuse-funded models keep their prepaid `zuse-usd`
balance; cloud computers never draw on it.

## Member limits

Owners, admins and billing members can cap how many machine minutes each member
uses per billing period. Limits are off by default. A workspace-wide default
applies to every member; a per-member override replaces it, and an override with
no minutes means "no limit" for that member. Reads and writes go through
`GET` and `POST /v1/cloud/billing/member-limits` (RPC
`CloudBillingMemberLimits` and `CloudBillingMemberLimitsUpdate`, with an
expected revision). Migration `0077_member_minute_limits.sql` stores the
limits and each member's machine time per period.

Settlement adds every settled segment's machine time to its creator's period
total and recomputes that member's hold. A member at their limit cannot start
or resume cloud computers (`cloud_member_limit_reached`) and the runtime worker
pauses only their computers; everyone else keeps using the workspace plan.
Changing the limits recomputes every member hold at once. Totals reset with the
billing period.

## Publish and assign a deal

Install the optional Brokeboy migrations with the existing reviewed schema tool.
The optional installer now includes workspace agreements, membership journals and
financial bindings. It never publishes catalog data or migrates customer accounts
on startup.

Create a private processor price and reviewed catalog entry from
`infra/cloud/workspace-agreement.catalog.example.json`. Its amount is an example,
not a product default. Publish through `billing-catalog --catalog ...
--expected-revision ...`, preserving all other catalog entries. Custom plans must
be private and carry no items: no metering, no wallet grant. The included
machine minutes are host terms, recorded on each projected period.

Copy `infra/cloud/workspace-agreement.example.json`, set the negotiated terms,
explicit effective date in Unix milliseconds, unique retry key, expected workspace
revision and audit reason. A new terms version uses a new plan ID; existing terms
cannot be redefined.

```
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms /path/to/terms.json
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms /path/to/terms.json --apply
```

The second command previews. For an existing subscriber it calls the processor's
native subscription preview. Applying an immediate change uses Brokeboy's durable
subscription update. A future change must use the canonical paid-through date and
uses a subscription schedule. One pending change per owner prevents competing
intents; repeat the exact request after an interrupted operation. Processor failure
never grants a new workspace agreement. Applying to an unpaid pending processor
change may temporarily deny platform admission until canonical paid entitlement
projection catches up.

Ends-at is an explicit non-renewing term. Admission ends at that instant, and native
maintenance cancels its processor subscription with a stable retry identity. Billing
and retained data remain readable, and retained storage liabilities remain payable.
Custom subscriptions cannot enter the unrestricted processor plan-change portal.

`includedMachineMinutes` is the monthly allowance shared by the workspace; a
yearly agreement's period includes twelve months' worth. Agreement periods stop
at their allowance (hold reason `allowance-used`); embedded billing has no
metered pay as you go. `maxConcurrentMachines` limits hosted coding computers
independently of minutes. Own-machine and BYOK capability checks for explicitly
assigned deals require a canonical active/paid-through platform entitlement.
Used-up minutes do not cancel that entitlement. Historical default local
operation is not newly gated. A workspace without an agreement buys the public
plans at checkout and has every capability.

## Historical seat compatibility

New enterprise and seat-priced offers are outside this rollout. Operator catalog
publication, agreement assignment/preview and checkout reject seat pricing with
`workspace_seat_pricing_unavailable`. Partner agreements have only a workspace
platform fee and the independently configured machine-minute allowance.

The adapter retains parsing and canonical reconciliation of previously recorded
base/seat processor lines so financial recovery cannot discard historical
liabilities. This compatibility does not expose
an enterprise checkout or a seat offer in the product. Existing immutable records
and their financial identities remain readable.

## Explicit personal billing cutover

No startup or catalog publication moves financial ownership. Configure both the
original personal account and destination workspace in the Rust/native writer
allowlists and give both explicit Rust billing ownership. Do not enroll the empty
destination: doing so would create a second financial identity.

The operator command verifies the original user's active destination WorkOS
membership and uses that membership to bind migrated private chats. Preview first:

```
cargo run -p zuse-cloud-api -- billing-workspace-cutover --source USER --workspace organization:ORG --idempotency-key HANDOFF --reason 'Reviewed default workspace adoption'
```

Stop/drain all old API and worker versions, finish pending wallet reservations,
native operations and meter exports, and stop hosted resources.
Resolve any existing destination financial state explicitly. Apply with the same
arguments plus `--apply --writers-drained`. Do not assert writers are drained while
an older deployment can still write.

The handoff takes creation and billing ownership fences, rejects running resources
and unresolved liabilities, and atomically rekeys host accounting and eligible stopped
resource ownership. With `CLOUD_DATA_ENCRYPTION_KEY` (or the existing runtime vault
key fallback), the operator command authenticates and reseals known database
ciphertext under its destination ownership context before changing ownership.
The transcript content key stays identical, so retained transcript objects do not
need rewriting. Admissions, history, preparation logs, inline tool chunks, task
policies/session metadata/queue/presentation, launch intents and project secrets
have explicit rewrap contracts. Plaintext environment and machine recipes move
with their projects. Old runtime and boot credentials and edit leases are retired.
The command verifies all ciphertext before writing, and its authenticated rewrap,
resource ownership updates and financial identity binding commit in one PostgreSQL
transaction. A malformed envelope or another blocker leaves both owners unchanged.

Native GitHub links have a separate optional authority handoff using the existing
GitHub operator configuration. The original user must also be a destination
workspace administrator and a freshly verified GitHub installation administrator;
writable repository subsets do not suffice. The transaction checks OAuth version,
scope epochs and installation revisions again, moves links, invalidates scope
epochs and cancels old pending link operations. Personal OAuth credentials remain
byte-for-byte unchanged. Expired OAuth requires an explicit login first; preview
never refreshes personal credentials implicitly.
Configure both source and destination in `ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS` and
provide the existing native GitHub App/OAuth configuration to enable this hook.
Without that authority configuration, existing installation links remain blockers.

Preview lists precise remaining blockers: `billing_cutover_data_key_required`,
`billing_cutover_object_store_rewrap_required` for object-backed tool chunks or
launch assets, `billing_cutover_provider_grant_retirement_required` for unexpired
provider grants, `billing_cutover_commands_must_be_drained`,
`billing_cutover_legacy_message_rewrap_required` for the retired message format,
and `billing_cutover_legacy_github_authority_required` for links without a verified
native installation. The command does **not** implement external object rewrites
or provider artifact ownership transfer: accounts with object-backed tool chunks,
launch assets, machine images, project cache entries/operations/preparation or
source bundles remain blocked. Supplying the database encryption key alone cannot
make those external artifacts portable. Complete a separately reviewed provider or
object-store handoff before using this command; never delete their receipts or
relabel their ciphertext to bypass preflight. This boundary does not apply to
retained transcript objects, whose unchanged content key is explicitly rewrapped.
Ambiguous creators and old runtime versions remain
quarantined. Any blocker or ciphertext authentication failure aborts all ownership
and financial writes. These hooks change neither Brokeboy scopes nor external customer,
subscription, wallet, grant, movement, reservation or operation identities. A
workspace-to-financial-owner binding translates every native customer-scoped call.
Late native webhooks reverse-route to the new host owner. The old personal Rust
writer and configuration-removal fallback are denied permanently. Repeating the
same completed handoff returns its receipt; a different destination or intent fails.

This is a one-way ownership handoff requiring an explicit reviewed reverse
migration, not an environment-variable rollback. Existing invoices and their
processor-side invoice credit retain their original financial identity.

## Model controls

Workspace model settings expose personal-first ordering, per-connection priorities,
model allowlists and an administrator policy governing personal API keys. Personal
provider subscriptions remain personal. Policy changes are checked during request
admission and ongoing transport leases. All workspace-owned API keys stay server-side: enrolled hosted tasks receive only
a purpose-limited proxy credential bound to their creator, original membership,
runtime generation and credential incarnation, selected key and authority epoch.
The proxy rechecks these bindings during requests and streaming leases, and supports
provider model catalogs without returning keys. Personal raw-secret grants reject
model-restricted or gateway-bound keys so those requests also use the enforcing
proxy. An upstream key already disclosed by an older runtime requires provider-side
rotation; expiration of its old Zuse envelope cannot retract a copied provider key.

Custom gateways use an explicitly selected connection's encrypted secret and a
configured Messages, Responses or Chat Completions protocol. They require HTTPS on
port 443. Every outbound operation resolves and pins public DNS addresses, rejects
private and reserved destinations, disables ambient proxies and redirects, and pins
the selected credential epoch. No workspace API returns raw keys. Editing a gateway
or revoking a connection invalidates its active authority lease; no other personal
key is substituted for the gateway connection.

URL/IP rejection is tested for custom HTTPS gateways; no live gateway or
merchant configuration is certified by these tests.

Invoice drain checks paginate canonical Stripe invoices beyond the first 100 under
the verified financial customer. Each page validates customer identity, mode and
invoice status; identical overlapping rows are deduplicated. Conflicting duplicate
observations, repeated cursors, malformed pages or more than 100 pages fail closed
with `workspace_invoice_reconciliation_required` for explicit operator review.
The read does not forgive unpaid invoices or mutate customer balances.
