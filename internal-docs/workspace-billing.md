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

## Prices in rupees and UPI

UPI pays only for prices set in rupees. Stripe converts dollar prices for
customers abroad, but a converted subscription takes only cards and wallets.

Each Stripe price a Cloud checkout uses therefore has a rupee amount in its
`currency_options`: the plan, the pay-as-you-go price and the first-week fee.
Checkout then uses rupees for customers in India by itself; if one of the
prices has no rupee amount, the whole checkout falls back to converted dollars
and UPI is gone. Price ids stay the same, so nothing here depends on currency.

- **A rupee amount is final.** Stripe neither changes nor removes a currency on
  a price. Another amount needs a new price and its id in the environment.
- Automatic UPI payments stop at 15,000 rupees each. Stripe does not offer UPI
  on dearer plans.
- Later UPI payments take a day or more: Stripe tells the customer first. The
  subscription stays active meanwhile.
- A customer keeps the currency of their first invoice. One billed in rupees
  has no dollar invoice credit.
- The one first week per person also counts UPI addresses, kept as a keyed digest.
