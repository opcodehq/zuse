# Prod database connections: a restart can't get back in

A deploy or rollback restarts the API, the API can't get enough database connections while every desktop reconnects, and it crash-loops. Users see every cloud chat stuck on saved items and "Reconnecting".

## Symptom (what the user saw)

- Every cloud surface shows only saved items and keeps reconnecting.
- `https://api-rust.zuse.sh/readyz` returns 502; `zuse-production-api-1` is `Restarting`.

## Occurrences

| Date | What happened | Duration | Fix |
|---|---|---|---|
| 2026-12-18 17:58–18:05Z | The deploy of `89886f39` (Boundless) restarted the API. It logged `Cloud database pool exhausted` and exited with `pool timed out while waiting for an open connection` 5 s after start, every restart. Rolling back to `e051fde3` crash-looped the same way: the release didn't matter. | ~7 min API, workers back ~18:07Z | `ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000` in prod `api.env`; then API up, workers started. ZUSE-71. |

## Root causes

1. **Prod Postgres allows 25 connections, 3 reserved for superusers.** In steady state the app plus platform sessions leave almost nothing free; operator connections get `remaining connection slots are reserved` (seen all day 2026-12-18).
2. **The serve role's shared pool is 3 connections** (`crates/cloud/src/db.rs` budget: `shared=3 read_only=2 receipts=1 worker_locks=2`). Right after a restart every desktop reconnects at once and fills it.
3. **A startup task treats a 5 s acquire timeout as fatal.** `Error: pool timed out while waiting for an open connection` exits the process, so the API never survives the reconnect surge it causes.

## Fixes that worked / fixes that didn't

- Worked: a 30 s acquire timeout (`ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000`, prod `api.env`, 2026-12-18).
- Didn't: rolling back. The old release hits the same limit.
- Rejected: `ZUSE_CLOUD_DB_MAX_CONNECTIONS=12` for the API. It came up, but its budget grew to 16 and left no room for the workers.

## Invariants

| ID | Invariant | Guard | Status |
|---|---|---|---|
| DB-1 | The API never exits because a pool acquire timed out during startup; startup work that needs the database waits or retries in the background. | MISSING. Spec: a `zuse-cloud` test that starts serve against a pool of 1 held connection and asserts the process keeps running and `readyz` turns 200 once the connection is released. | MISSING |
| DB-2 | Prod has headroom for one full restart of every service: free connections ≥ the largest service's `total_with_executor`. | MISSING. Spec: `deploy-prod.sh` refuses to restart when `max_connections - superuser_reserved - active` is below the new serve budget, and says so. | MISSING |
| DB-3 | Each service's connection budget is logged at start (`Database connection budget …`). | `crates/cloud/src/db.rs` | TESTED |

## Before you deploy prod, read this

1. Check free connections first. If operator `psql` gets `remaining connection slots are reserved`, the API will not survive a restart either.
2. Keep `ZUSE_CLOUD_DB_ACQUIRE_TIMEOUT_MS=30000` in prod `api.env` until DB-1 is fixed in code.
3. If the API crash-loops on `pool timed out`, raising the acquire timeout gets it up. A rollback alone does not.
4. Don't kill a running `deploy-prod.sh` with `pkill -f` from a shell whose own command line contains the pattern: it kills that shell too. Use the PID.

## Related

- ZUSE-71 (database connection limit).
- [reconnect.md](reconnect.md): users must never see a reconnect from a deploy.
