# Credits production launch

Status: plan, 2026-12-15. Nothing here is applied to production yet.

Owner decision (2026-12-15): launch Zuse credits for every paying cloud account.

## Where production is today

- Credit-model turns reserve funds through embedded billing:
  1. `Ledger::admit`
  2. `Store::reserve_hosted_model`
  3. `BillingControl::reserve_hosted_model`
  4. `native_for(owner)`
- Production has no embedded billing:
  - `ZUSE_BROKEBOY_ACCOUNTS` is unset, so `NativeBilling::from_env` returns `None`.
  - Every credit turn fails with 503 `embedded_billing_disabled` before any provider call.
  - `zuse_inference_requests` rows end in `reservation_unknown`.
- Staging has never run it either: `zuse_brokeboy_accounts` is empty in both schemas, and staging has no inference config.
- Credits have never been served end to end in any environment, only in tests.
- The schema is already installed in production. `zuse_brokeboy_accounts`, `zuse_brokeboy_model_requests` and `zuse_brokeboy_financial_bindings` exist.
- `ZUSE_CLOUD_ACCESS_POLICY=entitled`, so billing writes are open to every account. 41 accounts have `billing` ownership with backend `rust`.
- Paying accounts:
  - 6 accounts have entitlements.
  - 4 are Stripe subscriptions on the legacy (non-embedded) billing path, with overage metering (`STRIPE_CLOUD_OVERAGE_*`).
  - 2 are manual comps: the owner personal account and the zuseish org.
- The inference provider account now has a verified card and a balance (402 `card_required`, then 429 `insufficient_credits`, both fixed 2026-12-15). A direct `kimi-k2.6` call returns 200.

## (1) What embedded billing needs to serve credits

### Configuration

Add to the API and `billing-worker` in production. The names follow `brokeboy-operations.md`.

| Setting | Production today | Needed |
|---|---|---|
| `ZUSE_BROKEBOY_ACCOUNTS` | unset | replaced by the wallet-only mode below (a per-account list cannot cover "everyone") |
| `BROKEBOY_ENVIRONMENT` | unset | `live` (live Stripe keys require `live`) |
| `BILLING_DEFAULT_PROVIDER` | `stripe` | unchanged |
| `API_ISSUER` | unset | `https://api-rust.zuse.sh` |
| `RELAY_MINT_PRIVATE_JWK` | unset | new signing key, generated on the host, never copied to the repo |
| `MACHINE_LIVE_CHECKOUT_ENABLED` | unset | `true` only once purchase is qualified (without it, balances read but purchases are unavailable) |
| Stripe keys and webhook secret | set | unchanged; the same webhook endpoint `/v1/billing/webhook/stripe` |
| Catalog | none published | publish once with `billing-catalog --expected-revision 0`, holding only the `zuse-usd` consumable feature and the two existing price IDs |

### Code: required, because enrollment today migrates the whole account

`billing-enroll` turns the account's subscriptions over to embedded billing.
- `--adopt-existing` is required for any account with a Stripe customer.
- It rejects an account with usage in its current period, which is every active subscriber.
- Embedded periods have no pay-as-you-go: cap 0 at the allowance. That would silently remove overage from the 4 Stripe subscribers.

So "enroll everyone" is not an option.

**PR A: wallet-only enrollment, opened by entitlement.** Design:

- **Marker:** a second enrollment mode, `zuse_brokeboy_accounts.mode = 'wallet'`.
  - It holds only the `zuse-usd` model wallet and the account's existing Stripe customer id, read from `api_stripe_customers`. It reuses that customer and never creates a second one.
  - Subscriptions, periods, overage, portal and settlement stay on the legacy path.
- **Seam:**
  - `native_for(owner)` stays subscription-only: active mode `full`.
  - A new `wallet_for(owner)` returns the native engine for mode `full` or `wallet`.
  - Callers switch to `wallet_for`:
    - `reserve_hosted_model`, `increase_hosted_model`, `settle_hosted_model` and `release_hosted_model` in `models.rs`
    - `native_prepaid_balance` and `native_prepaid_checkout` in `commerce.rs`
    - the model-request recovery in `billing-worker`
  - Nothing else changes.
- **Who gets a wallet:** under `ZUSE_CLOUD_ACCESS_POLICY=entitled`, every account that `inference::paid_subscription` accepts. That is the same gate that shows credit models (see `credits-product-model.md`).
  - Wallet enrollment is lazy and idempotent.
  - It is created on the first `GET /v1/billing/prepaid`, prepaid checkout or model reservation, under the existing `billing` ownership fence and advisory lock.
  - `ZUSE_BROKEBOY_ACCOUNTS` keeps its staging meaning: full enrollment for listed accounts only.
- **Webhooks:**
  - Embedded billing handles a Stripe event only if it carries the engine's operation metadata: wallet checkout sessions and their payment intents.
  - Every subscription or invoice event for a wallet-mode account stays on the legacy handler.
  - Test: a legacy subscription renewal for a wallet-mode account changes no embedded state.
- **Startup checks:**
  - Today `from_env` requires every embedded account to be in the billing writer list. Under `entitled` that holds trivially.
  - Keep the rule that an account with an embedded marker refuses legacy financial writes. Limit it to `full` mode, so wallet accounts keep their legacy subscription writes.
- **Tests (temporary schema plus loopback Stripe fixture, as in the existing native tests):**
  - Lazy wallet enrollment for a legacy subscriber leaves the entitlement, period and overage cap byte-identical.
  - Reserve, settle and release against the wallet.
  - A purchase webhook credits the wallet once, including on replay.
  - A legacy renewal webhook is not routed to embedded billing.
  - Insufficient funds refuse with 402 `insufficient_credits`.
  - A comp account (manual entitlement) gets a wallet.

**PR B: readable refusals** (mostly done in #957 and #958).
- An empty wallet maps to a chat message with a top-up action ("Add credits"), not `managed_inference_http_503`.
- Reuse the `inference_upstream_payment_required` work from #957 for the provider side.

**PR C: included credits, only if the owner chooses it (decision 2).**
- Embedded catalogs reject wallet grants. `agreement_catalog_carries_price_but_never_a_grant` enforces that.
- Monthly included credits for Cloud/Cloud Max need either:
  - a grant applied by the legacy renewal handler, as an idempotent wallet top-up keyed by the invoice id, or
  - a deliberate change to that validation.
- The first is safer: it is one ledger entry per paid invoice, with no subscription change.

## (2) Existing Stripe Cloud subscribers

With wallet-only enrollment:
- **Subscriptions, prices, renewal dates, overage cap and metering, and portal:** unchanged. They stay on the legacy writer; no `--adopt-existing`.
- **Customers:** no second Stripe customer. The wallet uses the customer id already in `api_stripe_customers`. Accounts without one get a customer on first purchase, as legacy checkout does today.
- **Billing ownership:** no change. The `zuse_rust_control_owners` `billing` row stays `rust`. The wallet runs under the same fence.
- **No double billing:**
  - Credits are bought only through explicit one-off checkout, the `prepaid.checkout` operation.
  - Machine time never draws on the wallet ("Cloud computers never draw on the model balance").
  - Model spend never touches the subscription invoice.
- **Retained legacy invoice credit:**
  - Stripe customer balance from the older `/v1/billing/prepaid` purchase path stays at Stripe and keeps applying to invoices. It is never copied into the wallet (documented behaviour).
  - The Settings view must label the two separately if both exist. Check the 4 subscribers' Stripe customer balances before launch: a read-only Stripe API call.

## (3) How users get credits

- **Buying (live):**
  - Settings → Billing calls `POST /v1/billing/prepaid/checkout` with `{amountCents, idempotencyKey}`, which returns a signed Stripe Checkout URL.
  - After payment, the `checkout.session.completed` webhook goes to `/v1/billing/webhook/stripe`, then the engine operation, then a wallet credit.
  - The desktop already has the views: `crates/ui/src/settings/cloud_billing.rs`, `crates/viewport/src/cloud_billing*.rs`.
  - Redirects never grant credit; only the signed webhook does.
- **Minimum purchase and presets:** set in PR A; proposal $10 / $25 / $50.
- **Pricing:** at provider cost, no markup (owner 2026-12-11), from `/etc/zuse/cloud/inference.models-128.json`, price version `cost-2026-12-11`.
- **Who can use credits:** paid plan owners only (`credits-product-model.md`). Free and trial accounts do not see credit models.
- **Included credits for subscribers:** none today; decision 2 below.
- **Provider float:** our Experiential Labs prepaid balance pays the provider. It needs auto-recharge, with a floor above the largest expected hourly spend. Each customer purchase is income; the provider balance is our cost.

## (4) Rollout

1. **Merge PR A and PR B** with full CI on Linux. No production effect: wallet mode is opened by a new switch, `ZUSE_CREDITS_WALLET=entitled`, which stays unset.
2. **Staging rehearsal:**
   - Add the inference config to staging `api.env`, using the same key or a separate staging key.
   - Set `BROKEBOY_ENVIRONMENT=test` with the Stripe test keys, `ZUSE_CREDITS_WALLET=entitled`, the checkout signer and `MACHINE_LIVE_CHECKOUT_ENABLED=true`.
   - Publish the staging catalog, deploy, and run with the staging owner account. Use the existing comp pattern from `comp-plan-rows.md` so it counts as paid.
   - Verify each of these:
     1. `GET /v1/billing/prepaid` creates the wallet: a `zuse_brokeboy_accounts` row with mode `wallet` and an unchanged entitlement and period.
     2. Buy $10 with a Stripe test card. Wallet = 10.000000 after the webhook. Replaying the webhook leaves it at 10.000000.
     3. E2E case 4 (Kimi credits) replies. `zuse_brokeboy_model_requests` ends `settled` with `actual_micros` > 0, the wallet is reduced by exactly that amount, and the `zuse_inference_requests` row is `settled`.
     4. Empty the wallet. The next credit turn is refused with the readable "Add credits" message and makes no provider call (no `zuse_inference_requests` row past `reserving`).
     5. A legacy subscriber fixture renewal webhook changes no `zuse_brokeboy_*` row.
3. **Production, config:**
   - Back up `api.env` and `worker.env` (`*.before-credits-<date>`).
   - Add `BROKEBOY_ENVIRONMENT=live`, `API_ISSUER`, `RELAY_MINT_PRIVATE_JWK`, `ZUSE_CREDITS_WALLET=entitled`. Leave `MACHINE_LIVE_CHECKOUT_ENABLED` unset for now.
   - Publish the live catalog (`--expected-revision 0`).
   - Deploy the API and `billing-worker` with matching config.
4. **Production, owner pilot:**
   - Owner personal account: open Settings (wallet created).
   - Owner grants the pilot wallet $5 through an operator `billing-operation` credit with an owner-approved idempotency key, or buys it once checkout is on (step 5).
   - Run E2E case 4 on production. It must reply and settle.
5. **Production, purchase:**
   - Set `MACHINE_LIVE_CHECKOUT_ENABLED=true`.
   - Owner buys $10 with a real card and confirms the wallet credit.
   - Refund it from the Stripe dashboard to confirm the refund path. Expect the wallet to be debited, or record that refunds are manual.
6. **Production, everyone:** nothing else to flip, since entitled accounts get a wallet lazily. Watch the first purchases.
7. **Verification queries** (run read-only against `zuse_production`):
   - `SELECT mode, state, count(*) FROM zuse_brokeboy_accounts GROUP BY 1,2;`
   - `SELECT state, count(*) FROM zuse_brokeboy_model_requests WHERE created_at > <launch> GROUP BY 1;` Any `reconciliation` or `failed` gets an alert.
   - `SELECT state, count(*) FROM zuse_inference_requests WHERE created_at > <launch> GROUP BY 1;` Must contain no `reservation_unknown`.
   - Legacy subscribers are unchanged: compare `api_entitlements` and `api_cloud_billing_periods` for the 4 Stripe accounts before and after (hash of rows).
8. **Rollback:**
   - Before any purchase: unset `ZUSE_CREDITS_WALLET` and redeploy. Wallet rows are inert; credit turns go back to failing closed, with no provider spend.
   - After purchases: do not delete wallets.
     - Unset `MACHINE_LIVE_CHECKOUT_ENABLED` to stop new purchases.
     - Keep reservations working so paid balances can be spent.
     - Or refund remaining balances through an owner-approved operator script.
   - The binary is binary-only and rolls back to the release before PR A. Wallet rows must not exist yet; otherwise keep PR A's binary.

## (5) Risks

- **Webhook routing:** a wrong handler for a legacy subscriber event could double-apply or drop a renewal. PR A's routing test and the staging fixture are the guard.
- **Provider float:** if our provider balance hits zero, every credit turn fails (402/429 upstream). Mitigation:
  - auto-recharge on the provider account
  - a balance alert
  - #957 so users see "temporarily unavailable"
- **At-cost pricing:** provider-side rounding or unmetered tokens make us lose money per turn. Estimates are holds and actual cost comes from provider usage, but there's no margin. Decide on a small margin (decision 3).
- **Live checkout signer:** this is a new secret. It belongs in 1Password, the same rule as the signing key ([[hetzner-security-hardening]]).
- **Host capacity:** the embedded engine opens its own pools (four connections plus two from the API) on a 2 GB host. Watch memory; the out-of-memory killer already hit release fetches today.
- **Refunds and disputes:** a dispute on a wallet purchase must debit the wallet or flag the account. Qualify this in step 5 or accept manual handling.
- **Legacy invoice credit confusion:** a subscriber with old Stripe customer balance sees two numbers. The UI labels them; support note.
- **Product wording:** `cloud-pricing-plans.md` says one shared credit balance draws for machine time and models, but the implementation keeps them separate (wallet = models only). The owner should confirm (decision 4).

## Decisions for the owner

1. Approve wallet-only enrollment, which leaves subscriptions, overage and portal on the current Stripe path, instead of migrating subscribers to embedded billing.
2. Included credits with Cloud/Cloud Max: none (buy only), or a monthly amount per plan, such as $X/month, which needs PR C.
3. Pricing: at cost (current decision) or with a margin, and the purchase presets and minimum.
4. Separate model wallet versus "one shared balance" wording in the plans copy.
5. Who may buy: paid plan owners only (current rule) or everyone signed in.
