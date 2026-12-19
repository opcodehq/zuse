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
| 2026-12-19 (prod) | Requests waited 15–30 s for a connection and failed with `database_pool_exhausted`; the desktop's send timed out. A serve session sat `idle in transaction` ~30 s after `SELECT pg_advisory_xact_lock(hashtextextended($1,0))`. Plugin operations (the desktop listing plugins for Personal and a workspace at once) each held a shared-pool transaction for their `plugin-operation:<tenant>` lock and then waited for another connection; the automation listener held a third connection forever. | Recurring, 30 s per stall | `swarajbachu/api-pool-no-held-connections`: plugin locks become session locks on a private connection, automation notifications ride the wakeups `LISTEN` connection, `fail` calls the executor before its transaction. |

## Root causes

1. **Prod Postgres allows 25 connections, 3 reserved for superusers.** In steady state the app plus platform sessions leave almost nothing free; operator connections get `remaining connection slots are reserved` (seen all day 2026-12-18).
2. **The serve role's shared pool is 3 connections** (`crates/cloud/src/db.rs` budget: `shared=3 read_only=2 receipts=1 worker_locks=2`). Right after a restart every desktop reconnects at once and fills it.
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

## Invariants

| ID | Invariant | Guard | Status |
|---|---|---|---|
| DB-1 | The API never exits because a pool acquire timed out during startup; startup work that needs the database waits or retries in the background. | MISSING. Spec: a `zuse-cloud` test that starts serve against a pool of 1 held connection and asserts the process keeps running and `readyz` turns 200 once the connection is released. | MISSING |
| DB-2 | Prod has headroom for one full restart of every service: free connections ≥ the largest service's `total_with_executor`. | MISSING. Spec: `deploy-prod.sh` refuses to restart when `max_connections - superuser_reserved - active` is below the new serve budget, and says so. | MISSING |
| DB-3 | Each service's connection budget is logged at start (`Database connection budget …`). | `crates/cloud/src/db.rs` | TESTED |
| DB-4 | Plugin operations hold no shared-pool connection while admitted: two concurrent operations and a fence inside one leave a 1-connection shared pool free, and still exclude other processes and transaction-scoped locks on the same key. | `plugins::tests::admitted_operations_hold_no_shared_pool_connection` (Postgres, ignored by default); `db::tests::plugin_operation_locks_never_come_from_the_shared_pool` (budget) | ADDED |
| DB-5 | No listener holds a shared-pool connection: serve hears `zuse_automation_work` on its wakeups `LISTEN` connection. | `db::wake::tests::automation_notifications_arrive_on_the_listen_connection` (Postgres, ignored by default) | ADDED |
| DB-6 | No serve code holds a shared-pool connection or transaction while it awaits another pool acquire, network I/O or a long-running operation. Remaining sites found by code reading on 2026-12-19, not fixed yet: billing checkout and prepaid checkout (Stripe calls and receipts-pool queries inside the transaction), GitHub reply delivery (GitHub calls inside one transaction per batch), device host link (tunnel provisioning inside the gate transaction when the device database is the main one), and the Discord worker when it has no reserved lock connection. | MISSING. Spec: per site, a Postgres test with a 1-connection shared pool that runs the operation against a stub upstream that blocks, and asserts `SELECT 1` on the shared pool succeeds within 1 s while the upstream call is pending. | MISSING |

## Before you touch database code, read this

1. Never keep a shared-pool `Transaction` or `PoolConnection` across another acquire, an HTTP call, an executor call or a sleep. Read first, call out, then write in a short transaction (re-check what you read under a row lock).
2. A lock that must outlive a request (advisory locks for whole operations, listeners) gets its own private connection, never the shared pool. Count it in `Budget`.
3. A cross-process lock waits with a bound and then refuses (`plugins_busy`); it never queues a connection behind it.

## Before you deploy prod, read this

1. Check free connections first. If operator `psql` gets `remaining connection slots are reserved`, the API will not survive a restart either.
2. Keep `ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000` in prod `api.env` until DB-1 is fixed in code.
3. If the API crash-loops on `pool timed out`, raising the acquire timeout gets it up. A rollback alone does not.
4. Don't kill a running `deploy-prod.sh` with `pkill -f` from a shell whose own command line contains the pattern: it kills that shell too. Use the PID.

## Related

- ZUSE-71 (database connection limit).
- [reconnect.md](reconnect.md): users must never see a reconnect from a deploy.
