# Credits production launch

Status: plan, 2026-12-15. Nothing here is applied to production yet. The code is in the PR "Bill credit-model usage to the plan allowance" (branch `swarajbachu/model-usage-shares-plan-allowance`).

## Owner decisions (2026-12-15)

1. **One pool.** There is no separate wallet. A Cloud or Cloud Max period's allowance covers machine minutes and credit-model usage together.
   - Usage past the allowance is pay as you go, through the existing Stripe overage meter and price, up to the existing cap.
   - Stripe bills it automatically. There are no packs, no top-ups and no embedded-billing enrollment.
2. **Plans include model usage**, through that shared pool.
3. **Price:** provider list price, no markup. This still needs the owner's confirmation, so it is a setting, not a constant (see "Rate").
4. **Buyers:** owners of paid plans only. This is the current rule (`inference::paid_subscription`).

## Where production is today

- Credit turns reserve through embedded billing. Production never enabled it, so every credit turn fails with 503 `embedded_billing_disabled` before any provider call, and its `zuse_inference_requests` row ends in `reservation_unknown`.
- Credits have never been served end to end in any environment, only in tests.
- `ZUSE_CLOUD_ACCESS_POLICY=entitled`, so billing writes are open to every account.
- Paying accounts: 6 have entitlements.
  - 4 are Stripe subscriptions with overage metering.
  - 2 are manual comps (`billing_provider='manual'`, `status='manual'`): the owner's personal account and the zuseish org.
- The inference provider account has a verified card and a balance. A direct call returns 200.

## Design

### Units: the allowance is already money

A machine-minute period stores its allowance, usage and cap in **credit micros** (USD micros at the list rate), not in hours:

- `included_provider_cost_micros` is $20 (Cloud) or $50 (Cloud Max).
- `machine-time` ledger rows are awake time × machine rate × $20 / 33,600.
- Hours and machine minutes exist only for display (`credit_machine_minutes`).

So model usage needs no conversion table. A request's provider cost, in USD micros, becomes credit at the model usage rate and debits the same micros:

| | Credit | Machine minutes | Default machine (4 vCPU / 16 GB) | Large (8 / 32) |
|---|---|---|---|---|
| 1 machine minute | $0.000595 | 1 | 15 s | 7.5 s |
| $1 of model usage at list price | $1.00 | 1,680 | 7 h | 3.5 h |
| Cloud allowance | $20 | 33,600 | 140 h | 70 h |
| Cloud Max allowance | $50 | 84,000 | 350 h | 175 h |

### Rate

`ZUSE_MODEL_USAGE_RATE_BASIS_POINTS` sets the credit charged per provider-cost micro, on the API process.

- Unset means 10000, which is list price with no markup.
- 12000 would be a 20% markup.
- Accepted values are 1 to 100000.
- Any other value, including `0`, refuses every credit request with 503 `model_usage_rate_invalid` instead of guessing a price. This is also the kill switch (see "Rollback").
- A hold records the rate it was approved at, so changing the setting never re-prices a running request.

### Flow

The turn lifecycle in `inference::ledger` is unchanged. Only the `Store::*_hosted_model` calls are routed differently:

- Accounts enrolled in embedded billing keep the wallet. None exist.
- Every other account uses the plan allowance.

| Step | Plan allowance (`billing/model_usage.rs`) |
|---|---|
| Reserve (before any upstream call) | Takes a per-account lock and reads the current period. It refuses with:<br>• `cloud_billing_period_missing` when there is no period<br>• `cloud_usage_plan_required` when the period is not a machine-minute plan<br>• `cloud_billing_hold` for grace, billing-hold or ended periods<br>• `cloud_usage_cap_reached` when the period is held, or when settled usage + other running holds + this estimate would pass the limit<br>The limit is allowance + cap with pay as you go, and the allowance alone without it (trial, agreement). Otherwise it inserts an `api_cloud_model_usage` row in state `held`, which expires after `MODEL_HOLD_MS` (1 h). |
| Settle (verified usage) | Charges `min(actual, held) × rate` to the period the hold was taken in. It writes these ledger rows:<br>• `provider-cost` (for margin reporting)<br>• `model-usage` (the credit)<br>• `included-allowance` / `overage-provider-cost` / `overage-charge` / `markup` / `overshoot-absorbed` or `manual-entitlement-credit`, from the same `settlement::deltas` machine time uses<br>Then it queues the Stripe meter delta (`export_overage`) and recomputes `usage_hold`. Repeating the same settlement is a no-op. An expired hold is released and answers `model_billing_window_closed`, which the ledger already treats as "release". |
| Release (failure or no usage) | Marks the row `released`. Releasing twice is a no-op, and a charged request is never released. |
| Recovery | `reconcile_inference` → `try_release_hosted_model` also finds plan holds. Holds past `expires_at` stop counting even if recovery is late. |

`model-usage` is one of `plans::CREDIT_USAGE_KINDS`, so it counts everywhere machine time counts:

- usage totals
- the hold
- the billing summary
- the overage export

Machine settlement after a credit turn sees the model usage, and the other way round.

### What the user sees

- **Refused credit turn:** the gateway answers 403 `{"error":"cloud_usage_cap_reached"}`. The engine shows: "Your Cloud plan's usage for this period is used up, including pay as you go up to your cap. Raise the cap in Settings → Billing to keep using credit models."
- **Shared pool:** reaching the cap with model usage sets `usage_hold`, which **pauses the account's cloud computers too** (migration 0054 trigger). That is the point of one pool, but it is new behaviour.
- **Usage summary:** model usage counts in machine minutes used. The Usage and Billing pages add "Machine time $X · Models $Y" once credit models are used.

### Comps and organizations

- **Manual comps:** periods with `billing_provider='manual'` and `status='manual'` draw on their allowance and cap like any plan. Their overage is credited (`manual-entitlement-credit`), never exported.
- **Organizations:** model usage counts against the workspace pool and against the creating member's own monthly limit.

### Unchanged

- The inference ledger's own guards still apply: $10 per computer and $50 per owner per rolling day, and 20 requests a minute per computer.
- The paid-plan gate for credit models is unchanged.
- The embedded-billing code is unchanged for enrolled accounts.

## Launch steps

1. Merge the PR, then deploy the server with `/root/deploy-prod.sh`. It applies migration `0107_model_usage.sql` (after main's `0106_slack_zapper_posts.sql`), which is additive: one table, no backfill.
2. Leave `ZUSE_MODEL_USAGE_RATE_BASIS_POINTS` unset (list price), unless the owner chooses a markup first.
3. Before deploying, run the "Production checks before" queries.
4. After deploying, the first real credit turn is the production test. There is no production test account, so there is no synthetic prod chat. Run "Production checks after" once turns appear.

## Staging rehearsal

Staging needs the inference config staged in `/etc/zuse/cloud/inference.env` and a machine-minute plan period for the test account. The provider calls are real and cost a few cents, so the operator runs them.

1. Deploy the branch build to staging and apply 0107 with `/root/staging-migrate.sh`. Confirm `SELECT to_regclass('api_cloud_model_usage')` is not null.
2. Confirm the test account's current period has `price_catalog_version='machine-minutes-v1'`, a `plan_id`, and status `active` or `manual`.
3. Send one credit-model message. Expect:
   - `zuse_inference_requests` reaches `settled`
   - `api_cloud_model_usage` is `settled` with `charge_micros = actual_micros` (rate 10000)
   - one `model-usage` and one `provider-cost` ledger row keyed `ledger:model-usage:inference:<id>` and `ledger:inference:<id>`
4. Check that the Usage page's "used" figure grew by `charge_micros` worth of machine minutes.
5. **Cap refusal:**
   1. Set the test period's cap with the cap API so the remaining room is below one turn's estimate.
   2. Send a message. Expect the "usage for this period is used up" text, no upstream call, and no new `api_cloud_model_usage` row.
   3. Restore the cap.
6. **Shared hold:**
   1. Push usage to the cap with a turn whose settlement reaches it.
   2. Expect `usage_hold=true`, cloud computers to pause, and the next credit turn to be refused.
   3. Raise the cap. The hold clears on the next settlement or cap change.
7. **Kill switch:**
   1. Set `ZUSE_MODEL_USAGE_RATE_BASIS_POINTS=0` and restart the API. A credit turn now fails with `model_usage_rate_invalid`.
   2. Unset it and restart.
8. **Cut-off turn:** delete the computer while the turn is streaming. Expect `settled` for the usage the provider reported, not `released`.
   - Once a turn is admitted, the server finishes the upstream request even if the computer goes away, and charges the real usage.
   - Holds are released only when dispatch fails, when no usage is reported, or when the hold expires. Refused turns sit in `reservation_unknown` or `admission_retired` until reconciliation releases them (up to 2 h).
9. Run the "Production checks after" queries against staging. All must return no rows, except the summaries.

## Staging rehearsal result (2026-12-15)

Staging server `cloud-staging-main-07e28809` (#964 merged with #959), on the comp period of the test account:

- Reply: a credit turn settled 15,303 micros as `model-usage`, `provider-cost` and `included-allowance`.
- Overage: with the allowance set to $0.02, a turn split into 4,697 inside the allowance and 10,594 of overage. The overage was credited (`manual-entitlement-credit`) and not exported.
- Cap refusal: the turn was refused before any provider call. No hold was written and no hold was set.
- Shared hold: model usage past a lowered cap set `usage_hold` with reason `cap-reached`, and computer creation was refused with `cloud_usage_hold`. Raising the cap cleared it.
- Kill switch: with rate `0`, the turn was refused before any provider call.
- Cut-off turn: the turn settled at 34,082 micros of actual usage.
- Every "after" check came back clean. Two refused turns were waiting for reconciliation.
- The released runtime shows a 403 refusal as `auth_failed`. The readable cap text needs a runtime built from #964.
- The rehearsal applied the model usage migration as `0106_model_usage.sql`. After main took 0106 for Slack, the migration became `0107_model_usage.sql` and the staging bookkeeping row for `0106_model_usage.sql` was removed, so main deploys pass the unknown-migration guard. The table stays; 0107 re-applies idempotently.

## Production checks before

```sql
-- Paid periods must be machine-minute plans; others get cloud_usage_plan_required.
SELECT billing_provider, status, price_catalog_version, plan_id, count(*)
FROM api_cloud_billing_periods
WHERE period_start <= extract(epoch FROM now())*1000 AND period_end > extract(epoch FROM now())*1000
GROUP BY 1,2,3,4;

-- Entitled accounts without a current plan period.
SELECT e.account_id FROM api_entitlements e
WHERE e.kind='cloud-workspace' AND e.status IN ('active','grace')
AND NOT EXISTS (SELECT 1 FROM api_cloud_billing_periods p WHERE p.account_id=e.account_id
  AND p.price_catalog_version='machine-minutes-v1'
  AND p.period_start <= extract(epoch FROM now())*1000 AND p.period_end > extract(epoch FROM now())*1000);
```

## Production checks after

```sql
-- Table installed.
SELECT to_regclass('api_cloud_model_usage');

-- Request states and money.
SELECT state, count(*), sum(actual_micros), sum(charge_micros) FROM api_cloud_model_usage GROUP BY state;

-- Every settled request has exactly its charge in the ledger (expect no rows).
SELECT m.account_id, m.request_id FROM api_cloud_model_usage m
LEFT JOIN api_cloud_billing_ledger l ON l.entry_id = 'ledger:model-usage:' || m.request_id
WHERE m.state='settled' AND l.amount_micros IS DISTINCT FROM m.charge_micros;

-- Turn outcome and billing agree (expect no rows). Set :deployed_at to the deploy time in ms.
SELECT i.account_id, i.request_id, i.state, m.state FROM zuse_inference_requests i
LEFT JOIN api_cloud_model_usage m ON m.account_id=i.account_id AND m.request_id='inference:'||i.request_id
WHERE i.created_at > :deployed_at
AND ((i.state='settled' AND (m.state IS DISTINCT FROM 'settled' OR m.actual_micros IS DISTINCT FROM i.actual_micros))
  OR (i.state='released' AND m.state='settled'));

-- Turns billing has not answered. A refused turn (cap, no plan) has no
-- api_cloud_model_usage row and waits in reservation_unknown until
-- reconciliation releases it; anything with a held row older than an hour is stuck.
SELECT i.state, m.state, count(*) FROM zuse_inference_requests i
LEFT JOIN api_cloud_model_usage m ON m.account_id=i.account_id AND m.request_id='inference:'||i.request_id
WHERE i.created_at > :deployed_at AND i.state IN ('reserving','reservation_unknown','reconciliation','admission_retired') GROUP BY 1,2;

-- Exported pay-as-you-go matches the ledger per period (expect no rows).
SELECT p.period_id FROM api_cloud_billing_periods p
WHERE p.billing_provider IN ('stripe','polar') AND p.period_end > :deployed_at
AND (SELECT COALESCE(sum(amount_cents),0) FROM api_cloud_billing_outbox o WHERE o.period_id=p.period_id)
 <> (SELECT (COALESCE(sum(amount_micros),0)+5000)/10000 FROM api_cloud_billing_ledger l WHERE l.period_id=p.period_id AND l.kind='overage-charge');

-- Holds left behind past expiry (informational; they no longer count).
SELECT count(*) FROM api_cloud_model_usage WHERE state='held' AND expires_at < extract(epoch FROM now())*1000;
```

## Rollback

- **Stop credit spending without a deploy:** set `ZUSE_MODEL_USAGE_RATE_BASIS_POINTS=0` in the API env and restart. Every credit request is refused, and machines are unaffected.
- **Code:** do a binary-only redeploy of the previous server. Migration 0107 stays (it is additive and unused by the old binary).
- Ledger rows and exported overage stay. They are real usage, already billed or credited.

## Risks

- **Machines pause on model spend.** A heavy credit-model user can pause their own computers by reaching the cap. This is intended by "one pool", but users have not seen it before.
- **Overage export timing:** a request settled after its period ended still bills to that period, and its export is clamped to the period end, as late machine settlement does.
- **Over-cap by concurrency with machines:** model holds are exact, but machine time settles later. Machine usage can push a period past its cap after a model hold was approved; `deltas` records that as `overshoot-absorbed`, the same as today.

## Owner decisions (2026-12-15, second round)

1. **Rate:** list price, so `ZUSE_MODEL_USAGE_RATE_BASIS_POINTS` stays unset (10000).
2. **Usage page:** one shared balance with split lines, "Machine time $X · Models $Y". The summary carries `machineUsageMicros` and `modelUsageMicros`.
3. **Trials and agreements:** credit models are allowed within the allowance and stop at it, with no pay as you go.
4. **Members:** per-member limits also cap a member's credit-model spend. Spend is attributed to the computer's creator, and the refusal is `cloud_member_limit_reached`.
