# Base follows runtime

Status: part 1 implemented (`Billing::turn_capability`, 2026-12-15). Part 2
is partly in (2026-12-20): a runtime cannot become stable until a verified
base boots it (ROLL-10 in `reliability/base-runtime-rollouts.md`, error
`runtime_release_stable_requires_base`), enforced by `set-runtime-release-state`,
`register-runtime-release --state stable` and `infra/cloud/promote.py`. The
`base-follow.py` tool that bakes the base automatically is not built yet.

## What happened

On 2026-12-15, runtime 8ba6785d (#937) was set stable in both environments.
The Boxd managed base stayed at 800566b2, which has runtime ede9764a baked in.
Every new computer then went through these steps:

1. It booted ede9764a from the base. The owner's account image is built on
   that base too, so it had the same runtime.
2. It ran the first turn on ede9764a.
3. About 6 s later, the in-place update moved it to 8ba6785d.

The first turn on native GPT failed with "model unavailable". The first turn on
a credit model failed with `managed_inference_http_503`. Both bugs were fixed by
#937, but that turn never ran on the #937 runtime.

The immediate fix was base `boxd/zuse-base-7909f417`, which has 8ba6785d baked
in. The rollout record is at `/root/runtime-release-8ba6785d/RESTORE.md` on the
prod host.

## Why the first turn was not held or retried

The design is in `internal-docs/cloud-runtime-updates.md`, under "When to swap".
It works as intended. The gap is in what it is told.

- Following the owner rule "updates never block messages" (#871), updates run
  in the background. A computer runs its first session on whatever runtime it
  booted.
- Only one mechanism makes a message wait for a newer runtime: **capability
  gating**. If a send needs a capability string that the runtime has not
  attested, admission calls `demand_runtime_update`
  (`crates/cloud/src/runtime/runtime_updates.rs`). That marks the update
  urgent and returns `RUNTIME_UPDATING`.
  - Server-orchestrated sends use `queue_while_waiting: true`
    (`cloud_orchestration.rs`). This includes the initial message delivered by
    `server-admitted-v2`. These sends are queued, not refused, and the update
    commit drains the queue.
  - So a held first turn already works end to end, but only when a capability
    says it should.
- #937 changed behaviour without adding a capability. It put credit models in
  the hosted model list, and it stopped credit launches from taking the native
  execution path.
  - ede9764a already attests `rust-native-models-v1` and
    `rust-managed-inference-v1`.
  - Admission therefore treated ede9764a as fully able to run native GPT and
    credit turns, and admitted the turn. The turn failed on the old code.
- Nothing retries a failed turn. A turn that reached the agent is terminal, and
  the update commit only drains *queued* commands. A blind re-run would risk
  doing side effects twice, so retry is not the right tool here.
- A second lag comes from the base itself:
  - Bases are rebuilt by hand. `cloud-runtime-release.yml` only builds, signs
    and uploads the runtime.
  - On top of that, account images (one per account) are built on the base. The
    hourly pass rebuilds them only after a new base is verified.
  - So a new runtime can take hours to reach first boot, or never reach it if
    nobody rebuilds the base.

## Proposal

### 1. Gate launch behaviour on capabilities (fixes the first turn, never blocks)

- When a runtime change alters what a launch can do, the runtime adds a new
  capability string and admission requires it for that launch. A capability
  names a contract, not a version.
- Derive the requirement from the shared billing rule (#939), in one place in
  admission. Every task command and the mailbox path already pass through
  there:
  - `Billing::Credits` requires `rust-managed-inference-v2`. The runtime
    advertises this once credit models are hosted and run on the Zuse harness
    (the #937 behaviour).
  - `Billing::Agent { native: true }` requires `rust-native-models-v2`.
  - `Billing::Agent { native: false }`, the CLI agents, keeps today's
    requirements.
- A runtime that is too old gets `demand_runtime_update`. When no release
  advertises the capability yet (`runtime_update_unavailable`), the turn runs
  as before, so the order of the server deploy and the runtime release does
  not matter:
  - The first message is queued with `waitingFor`. The urgent update usually
    lands within seconds (about 6 s in the 12-15 run), and the commit drains
    the queue.
  - Other messages and other launch kinds are never held. This respects
    "updates never block messages": it holds only a turn that the old runtime
    would fail anyway.
- Add a release checklist item and a CI test. A change under
  `apps/cloud-runtime/src/launch*` or `crates/engine/src/harness_models.rs`
  that changes launch routing must bump the matching capability. The test pins
  the Billing → capability table, so a new launch kind cannot ship without an
  entry.

Cost: one small PR. The runtime adds two strings to its attested capabilities,
and the server adds one `required_capability(billing)` function at admission
with a test. It needs one runtime release and one server deploy. It does not
need a new base, because old bases are covered by the update path.

### 2. Make the base follow every stable runtime (shrinks the window)

- Turn the hand procedure into a parameterised host tool,
  `infra/cloud/base-follow.py <runtime-sha256>`. Today the procedure is
  rename-patched from one `/root/runtime-release-*` directory to the next with
  `patch.py`. The new tool runs these steps in order:
  1. Download and verify the signed runtime from the staging bucket.
  2. Build the bundle from the previous verified base. The harness and
     catalogs are reused, and the bundle changes only `runtime` and
     `prepare-plan.json`.
  3. Run `prove live`. Retry once on `SupervisorProofIncomplete`, which hit a
     slow Boxd restore on 12-15.
  4. Package the candidate.
  5. Stage it in staging.
  6. Certify it with the running staging binary.
  7. Run the smoke and DNS smoke checks.
  8. Confirm the test machines are gone.
  9. Register the base in staging.
  10. Write `RESTORE.md`.
- Trigger: the runtime release ops `set-state <sha> stable` in staging. That is
  the moment a runtime becomes what computers update to. The tool runs on the
  prod host, because it needs Boxd credentials, the staging operator database
  URL and the staging worker env, none of which live in GitHub Actions. A
  systemd path unit or a queue row written by `set-state` starts it. About 10
  minutes of wall time and one Boxd machine at a time.
- Prod registration stays one operator command (`base-follow.py promote
  <release>`) that reuses the staging certification report. The same
  `set-state stable` step in prod can run it automatically once we trust it.
- When a base is newly verified, queue the account image rebuild for accounts
  active in the last 14 days right away, instead of waiting for the hourly
  pass. Old images keep serving until the new image verifies, as they do now.
- Keep two verified bases and retire older ones automatically. Host disk is at
  85-88% and each build dir is about 1 GB.

Part 1 is what makes the first turn correct. Part 2 makes the old-runtime first
turn rare and keeps capability gating cheap, because few computers ever hit
the urgent update.

### Not proposed

- **Blocking every first turn until the runtime is current.** This breaks
  "updates never block messages" and adds 1.2-2.8 s to every new computer that
  boots a stale image.
- **Retrying failed first turns.** The side effects of a turn that reached the
  agent are not idempotent.
