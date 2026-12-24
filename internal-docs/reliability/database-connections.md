# Prod database connections: a restart can't get back in, or the pool stalls

A deploy or rollback restarts the API, the API can't get enough database connections while every desktop reconnects, and it crash-loops. Users see every cloud chat stuck on saved items and "Reconnecting".

Or the API is up but its few shared connections are all held by code that waits for one more, so every request waits out the acquire timeout. Users see "Cloud service is unavailable" when they send.

## Symptom (what the user saw)

- Every cloud surface shows only saved items and keeps reconnecting.
- `https://api-rust.zuse.sh/readyz` returns 502; `zuse-production-api-1` is `Restarting`.
- Sending a message fails with "Cloud service is unavailable"; the API logs `database_pool_exhausted` after waiting 30 s in `sqlx::pool::acquire`.

## Occurrences

| Date | What happened | Duration | Fix |
|---|---|---|---|
| 2026-12-18 17:58–18:05Z | The deploy of `89886f39` (Boundless) restarted the API. It logged `Cloud database pool exhausted` and exited with `pool timed out while waiting for an open connection` 5 s after start, every restart. Rolling back to `e051fde3` crash-looped the same way: the release didn't matter. | ~7 min API, workers back ~18:07Z | `ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000` in prod `api.env`; then API up, workers started. ZUSE-71. |
| 2026-12-19 (prod) | Requests waited 15–30 s for a connection and failed with `database_pool_exhausted`; the desktop's send timed out. A serve session sat `idle in transaction` ~30 s after `SELECT pg_advisory_xact_lock(hashtextextended($1,0))`. Plugin operations (the desktop listing plugins for Personal and a workspace at once) each held a shared-pool transaction for their `plugin-operation:<tenant>` lock and then waited for another connection; the automation listener held a third connection forever. | Recurring, 30 s per stall | `swarajbachu/api-pool-no-held-connections` (#1119): plugin locks become session locks on a private connection, automation notifications ride the wakeups `LISTEN` connection, `fail` calls the executor before its transaction. |
| 2026-12-19 (code reading after ZUSE-78) | The same pattern in the rest of serve: checkout and prepaid checkout held the owner's billing transaction across Stripe calls and a receipts-pool acquire; the subscription webhook held its lock transaction across a Stripe fetch; GitHub reply delivery, merge-conflict checks and `@zuse` mention jobs held a `FOR UPDATE SKIP LOCKED` transaction across GitHub calls, the runtime's own transactions and computer creation; deliveries to cloud chats held one across `task_command_submit`; device links held a lock transaction across tunnel provisioning; inference recovery held a claim transaction while the ledger took more connections; Slack and Discord workers held a lock transaction per step on extra connections (or the shared pool without them). Not yet seen as an outage. | — | ZUSE-78, `swarajbachu/no-connection-across-network`: one process-wide session lock connection (`crate::db::session_lock`) replaces the plugin lock and chat-bridge worker lock pools; claim/lease then compare-and-set for queues; read, call out, re-check and write for checkout; a source check that fails on any new site. |
| 2026-12-24 | "there is already a transaction in progress", then a read failed with `sqlstate 25001`. A request dropped while its `BEGIN` was on the way (its client disconnected) left the transaction open: the driver counts a transaction only once `BEGIN` is answered, so it had none to roll back. A later write on that connection was saved only if somebody then committed there. | staging once, and production 7 times in 24 h, 2 of which failed the request | `after_release` in `crates/cloud/src/db.rs` ends such a transaction before anybody else gets the connection (DB-7). |
| 2026-12-23 14:10Z | A request failed with `sqlstate 40P01`. Every request with a connector proof first deletes up to 64 expired ones, in no fixed order; two at once locked the same rows in opposite order and Postgres ended one. | production, once | One request clears at a time, the others skip it, and a failed clean-up is only logged (DB-8). `FOR UPDATE SKIP LOCKED` is not possible there: the server's role may not update that table. |

## Root causes

1. **Prod Postgres allows 25 connections, 3 reserved for superusers.** In steady state the app plus platform sessions leave almost nothing free; operator connections get `remaining connection slots are reserved` (seen all day 2026-12-18).
2. **The serve role's shared pool is 3 connections** (`crates/cloud/src/db.rs` budget: `shared=3 read_only=2 receipts=1`, plus the `LISTEN` and session lock connections; before ZUSE-78 also `worker_locks=2` and a plugin lock connection). Right after a restart every desktop reconnects at once and fills it.
3. **A startup task treats a 5 s acquire timeout as fatal.** `Error: pool timed out while waiting for an open connection` exits the process, so the API never survives the reconnect surge it causes.
4. **Code holds a shared connection while it waits for another one.** `PluginControl::admit` began a transaction on the shared pool for its cross-process advisory lock and kept it for the whole operation, which ran more queries on the same pool and called upstream servers. The plugin gate admits two operations, so two of them held two connections and each waited for a third. `fence()` added a second held transaction inside an operation, and `fail()` called the executor and the pool inside its transaction.
5. **A listener held a shared connection forever.** `automation_notifications_listener` ran `PgListener::connect_with(&self.pool)`; sqlx keeps that `PoolConnection` for the listener's life, so serve's 3-connection shared pool was really 2.

## Fixes that worked / fixes that didn't

- Worked: a 30 s acquire timeout (`ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000`, prod `api.env`, 2026-12-18).
- Didn't: rolling back. The old release hits the same limit.
- Rejected: `ZUSE_CLOUD_DB_MAX_CONNECTIONS=12` for the API. It came up, but its budget grew to 16 and left no room for the workers.
- Worked (2026-12-19): plugin operation locks are `pg_try_advisory_lock` session locks on one private connection (`<role>-plugin-lock`, opened on the first plugin operation), retried for up to 10 s and then refused with `plugins_busy`. The connection is held only for each lock and unlock query. Session and transaction advisory locks on one key exclude each other, so the personal workspace migration and a member leaving a workspace, which take the same key with `pg_advisory_xact_lock` in their own transactions, still wait for an operation. `fence()` takes its lock the same way before it begins its short transaction.
- Worked (2026-12-19): serve's wakeups `LISTEN` connection also listens on `zuse_automation_work` (`Wakeups::subscribe_automation`). Without wakeups the fallback listener opens a private connection (`<role>-automation-listen`).
- Rejected: a bigger shared pool. Postgres allows 25 connections and that will not change; a connection held across a wait stalls any pool size once enough requests do it.
- Rejected (2026-12-24): asking each returned connection whether a transaction is open, in a query of its own. With 3 connections and 42 ms to the database that is 25% fewer requests per second (5.6 instead of 7.4). `BEGIN; ROLLBACK` sent ahead of the driver's own check costs nothing measurable.
- Worked (ZUSE-78): one session lock connection per process (`<role>-session-lock`, `crate::db::session_lock`), opened on the first lock and held only for each lock and unlock query. It replaces the plugin lock connection and the Slack/Discord worker lock pool, so serve's peak drops by up to two connections. Locks that must span a network call use it: device links (`37011`), subscription webhooks (`68129`), inference recovery (`87`), Slack and Discord worker steps, deliveries to cloud chats. It also takes an in-process lock per key, because every lock of the process shares one session and session locks are re-entrant.
- Worked (ZUSE-78): queues claim rows in a short transaction by moving their due time to a lease (`next_at`, `conflict_due_at`), commit, call GitHub, then write each outcome only while the row still carries that lease (GitHub replies, merge-conflict checks, `@zuse` mention jobs).
- Worked (ZUSE-78): checkout reads the owner's plans with their row versions (`xmin`) in a short transaction, asks Stripe with nothing held, and applies the answers in a second short transaction that refuses with `billing_checkout_busy` if any plan changed in between. Prepaid checkout, prepaid credit webhooks and the billing portal check ownership in a short transaction and commit before calling Stripe; exactly-once credit adjustments come from the delivery receipts and idempotency keys, as before.

## Invariants

| ID | Invariant | Guard | Status |
|---|---|---|---|
| DB-1 | The API never exits because a pool acquire timed out during startup; startup work that needs the database waits or retries in the background. | MISSING. Spec: a `zuse-cloud` test that starts serve against a pool of 1 held connection and asserts the process keeps running and `readyz` turns 200 once the connection is released. | MISSING |
| DB-2 | Prod has headroom for one full restart of every service: free connections ≥ the largest service's `total_with_executor`. | MISSING. Spec: `deploy-prod.sh` refuses to restart when `max_connections - superuser_reserved - active` is below the new serve budget, and says so. | MISSING |
| DB-3 | Each service's connection budget is logged at start (`Database connection budget …`). | `crates/cloud/src/db.rs` | TESTED |
| DB-4 | Plugin operations hold no shared-pool connection while admitted: two concurrent operations and a fence inside one leave a 1-connection shared pool free, and still exclude other processes and transaction-scoped locks on the same key. | `plugins::tests::admitted_operations_hold_no_shared_pool_connection` (Postgres, ignored by default); `db::tests::locks_never_come_from_the_shared_pool` (budget) | ADDED |
| DB-5 | No listener holds a shared-pool connection: serve hears `zuse_automation_work` on its wakeups `LISTEN` connection. | `db::wake::tests::automation_notifications_arrive_on_the_listen_connection` (Postgres, ignored by default) | ADDED |
| DB-6 | No serve code holds a shared-pool connection or transaction while it awaits another pool acquire, network I/O or a long-running operation. Locks that must span such a wait are session locks on the one lock connection (`crate::db::session_lock`); no lock adds a connection of its own. | `db::scope_lint::no_transaction_scope_awaits_anything_else` (source check: every `.await` between `begin`/`owned_transaction`/`acquire`/`locked` and its `commit`/`rollback`/`drop` must use that connection; run against main before this fix it flags every site in the ZUSE-78 row). `db::session_lock::tests::held_locks_exclude_everyone_without_holding_the_shared_pool`, `billing::payments::checkout::tests::checkout_reuses_identities_recovers_customers_and_activates_subscription` (billing on a 1-connection control pool, probed from inside the fake Stripe), `github::native::mentions_tests` (every fake GitHub call checks that all pool connections are idle) (Postgres, ignored by default). Partial: the source check lists the sites not fixed yet in `KNOWN`: embedded billing engine calls (`billing/native/*`), workspace directory calls under the organization lock (`routes/workspace_members*`, `workspace_administration`, `chat_sharing::update`, `personal_migration::migrate`), object storage calls (`drive/uploads`, `runtime/assets`, `drive_cleanup`, `tool_output`, `transcript`), Slack and Discord OAuth callbacks, and the operator plugin migration. Helpers that receive the transaction are trusted, so a network call inside one is not caught. | ADDED |
| DB-7 | A pooled connection is never used again with a transaction open on it. One the driver does not know of is ended as the connection comes back, in the round trip the driver makes there anyway; a failed one closes the connection (over TLS the driver's close waits for the server, which ends it after 5 minutes at most). Session settings and session locks stay. Each find logs one line, ordinary use none. | `crates/cloud/src/db.rs` `a_request_dropped_during_begin_leaves_no_transaction_open`, `a_connection_that_comes_back_in_a_transaction_is_clean_or_closed` (Postgres, ignored by default) | ADDED |
| DB-8 | A clean-up that a request carries never fails that request, and two of them never lock the same rows in opposite order. | `crates/cloud/src/routes/bridge_proof.rs` `two_requests_that_clear_expired_proofs_never_fail_each_other`, `a_request_goes_on_when_expired_proofs_cannot_be_cleared` (Postgres, ignored by default) | ADDED |

## Before you touch database code, read this

1. Never keep a shared-pool `Transaction` or `PoolConnection` across another acquire, an HTTP call, an executor call or a sleep. Read first, call out, then write in a short transaction (re-check what you read under a row lock, or compare-and-set on a lease or row version). `db::scope_lint` fails on new sites; don't add to its `KNOWN` list.
2. A lock that must outlive a request or span a call (advisory locks for whole operations, worker steps) is a session lock from `crate::db::session_lock`, never a transaction on the shared pool and never a new connection of its own. A holder must not take its own key with `pg_advisory_xact_lock` on another connection: it would wait for itself.
3. A cross-process lock waits with a bound and then refuses (`plugins_busy`); it never queues a connection behind it.

## Before you deploy prod, read this

1. Check free connections first. If operator `psql` gets `remaining connection slots are reserved`, the API will not survive a restart either.
2. Keep `ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000` in prod `api.env` until DB-1 is fixed in code.
3. If the API crash-loops on `pool timed out`, raising the acquire timeout gets it up. A rollback alone does not.
4. Don't kill a running `deploy-prod.sh` with `pkill -f` from a shell whose own command line contains the pattern: it kills that shell too. Use the PID.

## Related

- ZUSE-71 (database connection limit).
- ZUSE-78 (30 s stalls from connections held across network calls).
- [reconnect.md](reconnect.md): users must never see a reconnect from a deploy.
