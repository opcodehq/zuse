# Embedded billing operations

Zuse embeds Brokeboy at `1e35dc7925f7b4df49c05283f687f51a77886e8a`. Stripe remains the payment processor. Enable the same account list and environment in the cloud API and `billing-worker`. The default remains the existing backend until an operator enrolls an account.

The implementation includes subscription checkout and portal operations, signed webhook intake, customer/subscription adoption, host entitlement and machine-minute period projection, a prepaid `zuse-usd` balance for Zuse-funded models, durable model reservations/settlement/release/increases, maintenance and account-scoped operation recovery. Financial work retains the host's billing ownership fence.

Enrolled accounts buy the same public plans as everyone else: Cloud ($20/month, 33,600 machine minutes) and Cloud Max ($50/month, 84,000 machine minutes), or a negotiated workspace agreement with its own included machine minutes. Projection writes machine-minute periods; settlement counts machine time against the allowance like any other account. Embedded billing has no metered pay as you go, so its periods stop at their allowance (cap 0). Cloud computers never draw on the model balance. BYO provider usage is excluded.

## Install schema and publish pricing

Use the existing private-schema database workflow. Review `crates/cloud/migrations/0032_brokeboy.sql` and the workspace migrations it installs with, then run against the intended environment:

```sh
python3 infra/cloud/database.py --environment staging apply-brokeboy
python3 infra/cloud/database.py --environment staging check
```

The optional migrations verify the base ledger and environment, uses the same schema lock as bootstrap, and records its checksum transactionally. Startup never applies DDL. Brokeboy opens an independent SQLx 0.9 pool (four connections); the host remains on SQLx 0.8. Budget API and worker pools separately. The connection URL must select the same private schema for both versions, for example with URL-encoded `options=-csearch_path=zuse_staging`.

Configure secrets through the existing deployment environment, without copying values into the repository:

```sh
export ZUSE_BROKEBOY_ACCOUNTS='user-id'
export ZUSE_CLOUD_BILLING_WRITE_ACCOUNTS='user-id'
export BROKEBOY_ENVIRONMENT=test
export BILLING_DEFAULT_PROVIDER=stripe
export API_ISSUER=https://api-rust-stag.zuse.sh
```

Keep existing `ZUSE_CLOUD_DATABASE_URL`, `STRIPE_SECRET_KEY`, `STRIPE_WEBHOOK_SECRET`, the approved plan prices and signing key. Keep meter/export configuration for legacy accounts only. Stripe test keys require `test`; live keys require `live`. `MACHINE_LIVE_CHECKOUT_ENABLED=true` and `RELAY_MINT_PRIVATE_JWK` enable signed checkout, including in the sandbox. With checkout disabled, balance reads remain available but purchases are unavailable.

Copy `infra/cloud/brokeboy.catalog.example.json` into deployment configuration and replace the placeholder price IDs with the approved Cloud ($20) and Cloud Max ($50) monthly prices. Plans carry no items: machine minutes are host terms. Validation rejects native metered prices, overage items and wallet grants.

```sh
cargo run -p zuse-cloud-api -- billing-catalog \
  --catalog /path/to/reviewed-catalog.json --expected-revision 0
```

Later publication uses the next reviewed expected revision. It creates immutable plan versions; startup never republishes prices. Model balance amounts are exact six-place USD decimals.

## Enroll and serve

The account must already have explicit `billing` ownership set to `rust` by the existing ownership workflow. New empty accounts can be enrolled directly:

```sh
cargo run -p zuse-cloud-api -- billing-enroll --owner user-id
```

For an existing account, inspect its current subscriptions and financial operations, fence/drain older API workers, then use:

```sh
cargo run -p zuse-cloud-api -- billing-enroll --owner user-id --adopt-existing
```

Adoption retains Stripe customer and subscription IDs. It does not recreate subscriptions, charge the customer, or transfer invoice credit. An interrupted enrollment remains `initializing`, preventing checkout from falling back to the old writer. Repeat enrollment to resume. Active enrollment is idempotent. Adoption rejects a current period with recorded usage: reconcile its consumed allowance, pending reservations and exports before cutover. This is not an automatic mid-period balance migration. Existing native subscriptions or balances using the earlier model-only feature also need a reviewed cutover; publishing a new catalog does not rewrite immutable subscription versions. Accounts with active subscriptions across multiple processors require reconciliation before enrollment.

Run the API and the existing `billing-worker` with matching configuration. The worker durably processes notifications, retries recoverable operations, projects canonical subscriptions, and recovers model billing requests. It runs bounded native maintenance under each account's existing ownership fence. Allow up to one worker polling interval for payment confirmation to appear in Zuse. Configure the Stripe endpoint as `/v1/billing/webhook/stripe`; the original raw signed bytes are required. The same route selects the correct financial handler, while historical invoice-credit purchases keep their original adjustment handling.

The enrollment marker is durable. Removing the account allowlist is not a rollback: startup rejects legacy financial writing for an enrolled account. To disable activity, stop the writer or hand off its existing billing ownership fence. Reverting the binary requires a reviewed account handoff that drains pending work and preserves receipts; an older binary does not understand the new marker.

For Polar, configure its token, signing secret and `POLAR_PRODUCT_CLOUD_WORKSPACE_STANDARD_V1`. `POLAR_LEGACY_LITERAL_SECRET=true` is required for older endpoints signing with literal secret bytes. Native Polar merchant flows still need qualification against the actual account.

## Wallet and model calls

`GET /v1/billing/prepaid` returns the model balance for enrolled accounts. Retained legacy Stripe invoice credit stays at Stripe and applies to invoices; it is never copied into the model balance. There is no automatic wallet-to-invoice transfer.

Existing checkout endpoints accept optional `idempotencyKey`; the desktop supplies one. Reuse it after a lost reply, and use a new key for a deliberate new purchase. Saved checkout payloads preserve signed return URLs across retries. A created checkout is pending payment until canonical paid state is observed; unsigned redirects never grant credit.

Zuse-funded inference integrations use the trusted server methods on `Store`:

1. `reserve_hosted_model(owner, ModelReservation, now)` before calling a paid provider. The request identifies the chat, model and an estimated USD cost in micros.
2. `increase_hosted_model(owner, request_id, total_micros)` before spending beyond the funded hold.
3. `settle_hosted_model(owner, request_id, actual_micros)` after receiving authoritative usage, including partial work on cancellation.
4. `release_hosted_model` when no billable work occurred, or to waive unverified work when the billing window closes.

New model reservations release at their one-hour expiry, including if gateway maintenance is unavailable. An estimate is a hold, never authoritative usage. Only verified actual usage settles within that window; afterward the cost is absorbed by Zuse and the request cannot debit later funding. An already committed verified debit can still recover a lost acknowledgement using its original idempotency key. Stable host request records prevent duplicate debits. Insufficient initial funding refuses admission. Never call these methods for local or BYO provider subscriptions, and never derive actual cost from client-provided totals. Historical estimated charges need separate inspection and correction; this policy does not automatically refund them.

`GET /v1/billing/models/usage?limit=50&cursor=...` exposes paginated account-scoped model/chat/request attribution to authorized billing readers. Usage attribution stays separate by resource.

## Inspect and recover

```sh
cargo run -p zuse-cloud-api -- billing-operation \
  --owner user-id --operation payment:operation-key
cargo run -p zuse-cloud-api -- billing-operation \
  --owner user-id --operation payment:operation-key --retry
cargo run -p zuse-cloud-api -- billing-worker --once
```

Inspect status/result/error. `pending`, `processing`, `failed` and `reconciliation` are not payment success. Retry retains the native provider identity and external intent. Do not substitute a fresh key to bypass an ambiguous payment. Reconciliation requiring authoritative external evidence remains an operator action; the CLI does not guess a financial outcome.

## Verification

The native tests use a temporary PostgreSQL schema and a loopback Stripe HTTP fixture. They do not read deployment credentials or make live payments:

```sh
ZUSE_CLOUD_TEST_DATABASE_URL=postgresql://user@localhost/disposable_database \
  cargo test -p zuse-cloud --lib billing:: -- --include-ignored
python3 infra/cloud/tests/database.py
cargo check -p zuse-cloud-api
```

Before enabling a merchant account, repeat checkout, signed public delivery, renewal, refunds/disputes, existing-customer adoption and restore/replay against that account's Stripe sandbox. Upstream merchant qualification does not establish that this host's deployment is configured correctly. No account is enrolled or balance transferred merely by installing this code.
