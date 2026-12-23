# Workspace billing

A workspace has one subscription and one pool of machine minutes that every member
shares. Roles and access are in [workspace accounts](workspace-accounts.md).

## Plans

- **Cloud**: $20/month, 33,600 machine minutes.
- **Cloud Max**: $50/month, 84,000 machine minutes.
- A $1 first-week trial, once per workspace.
- Pay as you go past the allowance, up to the monthly cap the workspace sets.

Members are free; standard plans have no seat charge. Plan changes, checkout, the
pay-as-you-go cap, member limits and clearing holds need billing access (owner,
admin or billing). No other role has it, including roles added later.

Zuse-funded models keep their own prepaid `zuse-usd` balance. Cloud computers never
draw on it.

## Who used the minutes

Settlement (`billing/settlement.rs`) splits each computer's machine time by the
turn that was running (`billing/turn_attribution.rs`): time while a turn runs counts
against the member who sent it; time with no turn running counts against the
member who created the computer. Builds and storage aren't attributed to anyone.
Usage → Team shows the totals per member.

## Member limits

Owners, admins and billing members can cap each member's machine minutes per
billing period (`billing/member_limits.rs`, migration
`0078_member_minute_limits.sql`):

- off by default;
- a workspace default applies to every member without their own limit;
- a per-member override replaces it, and an override with no minutes means no limit.

API: `GET`/`POST /v1/cloud/billing/member-limits` (RPC `CloudBillingMemberLimits`
and `CloudBillingMemberLimitsUpdate`, with an expected revision).

When a member reaches their limit they can't start or resume cloud computers
(`cloud_member_limit_reached`, shown as "Monthly minute limit reached"), and the
runtime worker pauses only their computers. Everyone else keeps working. Changing
the limits recomputes every member's hold at once. Totals reset each billing period.

## Budgets

A budget is money, not minutes. There are three levels, all off until someone sets one:

- the workspace's month;
- a member's month inside it;
- one Intern's day, or one automation's run and day (`interns.md`, `automations.md`).

This computer's own budget is set under Settings, General, in both clients. A shared
workspace's sits above Member limits, and a member's budget is on their Member limits
row: Billing on desktop, Workspace on hosted web. The web app of a computer has neither
page, so it shows the workspace's amount under General. Everyone sees progress on the
Usage page.

Whoever sets a workspace or member budget (owners, admins and billing members) chooses
what happens when it is used up: notify, or pause. The arithmetic is shared by the
engine and the cloud API (`crates/protocol/src/budget.rs`). A level that pauses caps the
ones below it at what it has left. A notify-only level never holds anyone back.

Spend is an estimate: tokens at each model's published price, plus settled cloud usage.
Use on a subscription counts at the same prices, although the subscription doesn't bill
it, and the clients say so. Models without a known price aren't counted and the Usage
page says that too. Only chats in Zuse count, not other sessions of the same agent.
Months and days are UTC.

At 80% and at 100% each level raises one notice. Its ID is made from the month, level,
amount and threshold, so a dismissed one stays gone on every restart and a raised
budget starts over. A paused notice stays until work can start again.

Cloud use counts for the member who sent the turn it ran in, the same person whose
budget is checked. An agent's records without a known turn count for the computer's
creator.

A computer reads its agents' logs for this at most every two seconds while turns run,
and not again while nothing runs.

When a budget pauses, turns already running finish and nothing is reserved for them, so
spend can pass the budget by what they use. New turns don't start:

- on a computer the message waits in the chat's queue and is sent by itself once the
  budget is raised, removed or the month ends (`crates/engine/src/budgets.rs`);
- in the cloud, turn admission refuses with `workspace_budget_reached` or
  `member_budget_reached` (`crates/cloud/src/billing/budgets.rs`). The check is on the
  server, so a client can't skip it.

A shared workspace keeps its budgets in the cloud (migration
`0120_workspace_budgets.sql`). Each computer reports its own month's estimate while a
budget is set and enforces the last budgets it read, also offline. A report can rise
but not fall. It is the member's own computer reporting, so local spend is a guide
rather than a bill. Without a shared workspace the budget covers this computer and
lives in `budgets-v1.json` in the profile. With no budget set nothing is measured,
reported or shown.

API: `GET`/`POST /v1/cloud/budgets` (RPC `Budgets`, `WatchBudgets`, `BudgetsUpdate` on a
computer; `CloudBudgets`, `CloudBudgetsUpdate` for clients without one), with an
expected revision, and `POST /v1/cloud/budgets/local-spend`.

## Custom agreements

Custom deals are private plans assigned to one workspace. The price and the included
machine minutes are set separately; a zero-minute agreement can allow own-machine
and own-key use without hosted computers.

1. Install the optional billing migrations with the existing schema tool
   (`python3 infra/cloud/database.py --environment staging apply-brokeboy`). Nothing
   is published or migrated on startup.
2. Create a private processor price and a catalog entry from
   `infra/cloud/workspace-agreement.catalog.example.json` (the amount is only an
   example). Publish with `billing-catalog --catalog ... --expected-revision ...`,
   keeping every other catalog entry. Custom plans must be private and carry no
   metered items or wallet grants.
3. Copy `infra/cloud/workspace-agreement.example.json` and fill in the terms, the
   effective date (Unix ms), a unique retry key, the expected revision and an audit
   reason. Terms are fixed per plan ID; new terms need a new plan ID.

```
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms terms.json
cargo run -p zuse-cloud-api -- billing-agreement --owner organization:ORG --terms terms.json --apply
```

The first command shows the current agreement, the second previews (including the
processor's proration for an existing subscriber), the third applies. Immediate
changes use the durable subscription update; future changes use a subscription
schedule on the paid-through date. Only one change per workspace can be pending;
after an interruption, repeat the exact request. A processor failure never grants
the new agreement.

Agreement terms:

- `includedMachineMinutes`: the monthly allowance (a yearly period includes twelve
  months' worth). Agreement periods stop at the allowance (hold reason
  `allowance-used`); there is no pay as you go.
- `maxConcurrentMachines`: caps running computers, separately from minutes.
- `endsAt`: a non-renewing end. Admission stops then and the processor subscription
  is cancelled; billing history and retained data stay readable.
- `seatPriceMicros`: only on legacy terms. New offers with seat pricing are rejected
  (`workspace_seat_pricing_unavailable`); old seat lines are still parsed so past
  charges reconcile.

Custom subscriptions can't use the self-service plan-change portal. A limited
payment and invoice portal is available only when
`STRIPE_WORKSPACE_PORTAL_CONFIGURATION` names a configuration with subscription
updates turned off.

## Moving a personal billing account to a workspace

`billing-workspace-cutover` moves one user's existing billing account, and their
chats and computers, into a workspace they belong to. It keeps the same processor
customer and wallet. It is one-way; going back needs its own reviewed migration.

Before running it:

- add both the user and the workspace to the Rust and native writer allowlists and
  give both Rust billing ownership. Don't enroll the empty workspace, or it gets a
  second financial identity;
- stop or drain every old API and worker version, finish pending wallet
  reservations and meter exports, and stop the user's hosted computers.

Preview, then apply with the same arguments plus `--apply --writers-drained`:

```
cargo run -p zuse-cloud-api -- billing-workspace-cutover --source USER --workspace organization:ORG --idempotency-key HANDOFF --reason 'Reviewed workspace adoption'
```

In one PostgreSQL transaction the command checks the user's active membership,
re-encrypts the database ciphertext under the workspace (needs
`CLOUD_DATA_ENCRYPTION_KEY` or the runtime vault key), moves stopped resources and
host accounting, and binds the workspace to the existing financial identity.
Transcript objects keep their content key, so they don't need rewriting. Late
processor webhooks are routed to the workspace, and the old personal writer is
denied from then on. Rerunning a finished cutover returns its receipt.

GitHub links move too when the user is a workspace admin and a freshly verified
GitHub installation admin, and both owners are in `ZUSE_CLOUD_GITHUB_WRITE_ACCOUNTS`.
Personal OAuth credentials are left unchanged.

The preview lists anything that blocks the move; any blocker aborts everything:

| Blocker | Meaning |
| --- | --- |
| `billing_cutover_data_key_required` | no database encryption key configured |
| `billing_cutover_object_store_rewrap_required` | tool output or launch assets in object storage |
| `billing_cutover_provider_grant_retirement_required` | unexpired provider grants |
| `billing_cutover_commands_must_be_drained` | commands still running |
| `billing_cutover_legacy_message_rewrap_required` | messages in the retired format |
| `billing_cutover_legacy_github_authority_required` | GitHub links without a verified installation |

The command doesn't move objects held outside the database (object-backed tool
output, launch assets, machine images, project caches, source bundles). Accounts
that have them stay blocked until a separate provider or object-store move is done.
Never delete their receipts or relabel ciphertext to get past the check.

## Model keys and gateways

Workspace API keys never leave the server. Hosted chats get a proxy credential bound
to the chat creator, their membership, the runtime generation and the chosen key;
the proxy rechecks these during requests and while streaming. Editing a gateway or
revoking a connection ends its leases, and no other key is substituted. A key that
an older runtime already received has to be rotated at the provider.

Custom gateways speak Messages, Responses or Chat Completions over HTTPS on port 443.
Each call resolves and pins public DNS addresses, rejects private and reserved
addresses, and ignores proxies and redirects.

## Invoices

Invoice checks before closing or moving an account page through every Stripe invoice
for the customer, checking customer, mode and status on each page. Conflicting
duplicates, repeated cursors, malformed pages or more than 100 pages stop with
`workspace_invoice_reconciliation_required` for an operator to review. The check
never forgives or changes balances.
