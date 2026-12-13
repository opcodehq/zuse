# Update rollout

Run from a trusted operator checkout after merging the workflows to main:

```sh
python3 infra/cloud/release.py runtime <current-main-sha>
python3 infra/cloud/release.py codex 0.177.3
```

Each invocation publishes one architecture (x86_64 by default; CLI bundles also
support `--arch aarch64`). For Claude, Grok and subsequent Codex versions, pass
`--reader codex-claude-grok-candidate-v1` **only after testing that specific CLI
against the image format**, and repeat `--reader` for other supported formats.
The Codex 0.177.3 candidate includes that reader declaration automatically.
Do not treat the declaration as evidence: use an isolated staging session with
a backup, not user data. Never introduce an incompatible writer before shipping
a reader on both sides of the rollback boundary. The driver uses the existing
v1 CLI writers; do not use it for a format transition without updating the tests.

## Operator setup and safety

* Use Python 3 with psycopg 3, authenticated `gh` for this repo and a trusted
  `zuse-cloud-api` on PATH. Configure `ZUSE_STAGING_RELEASE_DATABASE_URL` privately with operator access
  and `options=-csearch_path%3Dzuse_staging`. Production promotion uses the
  `ZUSE_CLOUD_RELEASE_DATABASE_URL` secret in the production environment with
  `options=-csearch_path%3Dzuse_production`. Use the existing environment
  signing and bucket secrets; protect both environments and restrict to main.
* Configure `ZUSE_RELEASE_STAGING_WORKSPACE` with an already running, disposable
  staging computer on the correct architecture and staging channels. The driver
  never wakes one. It requires **a matching attestation and online binding**
  before and after certification. It times out after 30 minutes per wait.
* `ZUSE_RELEASE_CERTIFY` must be the absolute path to a trusted site-specific
  check. It receives `workspace_id runtime|codex|claude|grok manifest_path`.
  Exit zero only after verifying the exact digest, the supported base matrix
  (including retained cold launch), session continuation and rollback, and
  for the first Codex release a real ChatGPT-account Astra turn. Do not
  automatically start or stop paid computers. The driver does not supply
  test accounts or a live provider certification harness. Missing configuration,
  an unsuccessful check, or no adoption blocks promotion.
* The release command builds, signs, uploads and registers staging, then checks
  the designated staging computer. It never promotes. It prints the digest and
  build run ID for the separate `cloud-update-promote.yml` workflow.
* Dispatch promotion on main with `kind=runtime|harness`, `build_run`, `sha256`
  and `state=canary`. After checking the canary fleet, dispatch `kind`, `sha256` and
  `state=stable`. Stable promotion uses the registered canary release and does
  not depend on a retained build artifact. The production GitHub environment must have required
  reviewers and the `ZUSE_CLOUD_RELEASE_DATABASE_URL` operator secret. The
  workflow checks this policy before entering production and fails closed if
  reviewers are missing; protect
  it to main. Every production promotion requires that approval. Stable requires
  an existing canary registry row. The job uploads the identical signed bytes,
  and never starts, stops or wakes a computer.

## Inspect and recover

Run `infra/cloud/update-fleet.sql` with the operator search path. Its comments
explain channel overrides. A channel head isn't an offer. Null current means
unknown, not up-to-date. A null base compatibility flag may be superseded by a
machine-specific launcher receipt. Inspect worker logs for `Runtime launcher
upgrade deferred`. The worker only inspects already-online managed Boxd/Boat
machines and patches a recognized, protected helper layout. No root patch on
Prized, custom provider connections or unknown layouts. An old runtime must
already support polling to bootstrap. Gateway connection and message admission
never await update checks or downloads. Staged runtime swaps use the existing
idle boundary. Copying, signature checks and probes finish before that boundary;
the commit helper has a two-second bound, followed by at most 750 ms for its
installed report. A five-second server lease retains messages through commit
and reconnect; the local execution fence excludes active, queued and pending sends.

A worker sweep every five minutes expires attempts after 30 minutes without progress, including
sleep. Downloaded bytes and the staged/swapped milestones advance that deadline;
refreshing the URL does not. Historical attempt IDs remain valid for late reports
and each explicit failure counts once, even after a retry was offered. Timeouts are retryable,
not counted as bad releases. Two explicit failures suppress that digest. The
existing Update computer action is available for blocked sends, not an automatic
recreation. A replacement must report its own bindings before the picker can
trust CLI-dependent models. With no reported binding, support is unknown and
models remain offered; a running CLI rejection has a typed desktop error. An
initial turn requiring a pending Codex update stays durable and shows “Updating
Codex on this computer…” until adoption automatically releases that same turn.
The combined background status request is shared by both pollers on wake, with
a two-second timeout remembered until the next wake. Launcher backfill failures
use backoff and appear with progress/deadline fields in the fleet SQL. Run `python3 infra/cloud/tests/update-rollout.py`
for offline orchestration tests (not a real promotion).
