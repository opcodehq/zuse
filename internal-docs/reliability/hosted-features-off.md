# Shipped but off on the hosted servers, and nothing says so

A feature is merged, tested and documented, but the hosted servers never run
it. The worker it needs is not in the deploy, or its switch is not set. The
user uses the feature as designed, nothing happens, and no error appears.

## Symptom (what the user saw)

- 2026-12-17, Slack, staging: a cloud Intern ("seo agent") created "Hourly
  SEO/AEO regression check". The reply said it was saved off, waiting for
  approval. Nothing said it could never run. The owner reported that "staging
  automations don't work".

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-17 | this PR (`swarajbachu/run-cloud-automation-worker`) | No scheduled or event automation ever ran on a hosted server. `infra/cloud/single-host/compose.yaml` had no `automation-worker` service, and `ZUSE_AUTOMATIONS_ENABLED` was unset on the staging and production API containers. The API therefore refused every cloud computer's registration with `automations_disabled` (`zuse_rust_automation_registrations` on staging had 0 rows). The runtime bridge logged "Automation synchronization deferred" without the code and retried. The engine said "not ready; save disabled until its bridge connects", which reads as a temporary problem. An Intern's own save (always off until approved) passed with no warning. The feature had been documented as "run a dedicated worker" (`automations.md`) since the port, but no deploy file ever ran one. | Compose gains an `automation-worker` service under the `automations` profile. `deploy.py` selects it when `runtime.env` has `ZUSE_AUTOMATIONS_ENABLED=true` and rejects any value other than `true`/`false` (the binaries only accept `true`). The runtime passes `automations_disabled` to the engine. The engine then returns `cannotRun` on an Intern's save and `cloudUnavailable` in capabilities, and refuses a switch-on with a clear message. Owner decision in the same PR: what an Intern creates is on at once (Interns run with full access); on a cloud computer that can't run it yet it is saved off with `cannotRun`. The hosts still need the env line and `deploy.py up` (operator step). |
| 2026-12-24 | staging, gate flow 24; the same gap on production | A message on a credit model that had to wait was never sent. The API alone had the settings of the service's own models. When the worker was the first to look at the message, it refused it with `managed_inference_disabled`, every 30 seconds, without a log line. The person read "The computer could not start and needs attention". On the hosts `api.env` had the settings and `worker` did not get that file; `automation-worker` got the file, but its program never read them. | One call reads the models for every process, and `RuntimeControl::open` asks for them. The settings stand in `runtime.env`, the file all processes read; `deploy.py` refuses them elsewhere (HOSTED-5). The refusal is logged each time and ends after ten minutes with Retry (MSG-54). |
| 2026-12-27 | found by reading, with ZAP-88 in [cloud-intern-parity.md](cloud-intern-parity.md) | The automation worker could not wake a computer that keeps its transcript in object storage. The storage settings stand in `storage.env`, which only the API and `worker` read, and a process without them refuses the wake with `cloud_transcript_store_unavailable`. | `automation-worker` reads `storage.env` too (HOSTED-6). |

## Root causes

1. **Deployment is a separate artifact that nobody checks against the docs.**
   `automations.md` says to run `zuse-cloud-api automation-worker`. The
   single-host compose, the only deploy we use, never listed it. No test
   compares the worker subcommands in `apps/cloud/src/main.rs` with the
   compose services.
2. **Off by default, and off was silent.** Without the flag the API answers
   `automations_disabled`. The runtime and engine treated that like a
   temporary outage, so a permanent "this server doesn't do automations"
   looked the same as "still connecting".
3. **Verification ran with the flag on.** The acceptance launcher
   (`scripts/acceptance/team-live/launch.py`) sets
   `ZUSE_AUTOMATIONS_ENABLED=true` and starts the worker itself. Those runs
   proved the code but never the hosted configuration.
4. **Each process put its own setup together.** `serve` read the models after
   it had opened the runtime control, so the control in every other process was
   whole by its type, and refused what the API accepted.

## Fixes that worked / fixes that didn't

Worked (this PR, not yet deployed or verified in the real app):
- One switch per environment in `runtime.env` drives both the API routes and
  the worker's compose profile, the same way `ZUSE_CLOUD_ACCESS_POLICY`
  selects the billing and authority workers. The API and the worker can't
  disagree.
- A server refusal now reaches every place an automation is saved or turned
  on, not only a log line.

Didn't:
- Documentation alone. The cloud setup section was correct and was never
  applied.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| HOSTED-1 | `ZUSE_AUTOMATIONS_ENABLED=true` in an environment's `runtime.env` runs the automation worker in that environment only. Any value other than `true`/`false` is refused before deploy. | `infra/cloud/tests/single-host.py` `test_automations_flag_runs_the_automation_worker` (CI `cloud.yml`) | ADDED |
| HOSTED-2 | While a cloud computer's server hasn't accepted automations (connecting, or `automations_disabled`), an Intern's new automation is saved off with `cannotRun` giving the reason; with `automations_disabled`, capabilities report `cloudUnavailable` and switching one on fails with the same reason. All of it clears once registration succeeds, and a new one is then on. | `crates/engine/src/automations/tests.rs` `a_cloud_server_with_automations_off_says_so_where_they_are_saved` | ADDED |
| HOSTED-3 | Every long-running `zuse-cloud-api` subcommand that the product depends on (`worker`, `automation-worker`, `billing-worker`, `auth-worker`, ...) is a service in `infra/cloud/single-host/compose.yaml`, or is listed as deliberately not deployed. | MISSING spec: in `infra/cloud/tests/single-host.py`, parse the `Command` enum variants in `apps/cloud/src/main.rs` whose names end in `Worker`, map them to kebab-case, and assert that each appears as a `command:` in `compose.yaml` or in an explicit allow-list with a reason. It catches this incident: `AutomationWorker` with no service. | MISSING |
| HOSTED-4 | The desktop Intern and Automations pages show `cloudUnavailable` on the rows of an affected computer, not only in the toast on switch-on. | MISSING spec: UI test in `crates/ui/src/shell/automations/intern.rs`: give a cloud Intern capabilities `cloudUnavailable`, render its Automations section and assert that the notice text is shown. It needs the UI to read capabilities for Intern rows first. | MISSING |
| HOSTED-5 | Every process that can take a message knows the same models. The program cannot open the runtime control without them, and the settings stand only in the file all processes read. A new setting that `Models::from_env` reads must be added to the check. | `infra/cloud/tests/single-host.py` `test_every_process_gets_the_same_model_settings` (CI `cloud.yml`); `crates/cloud/src/runtime/admission_batch/tests/models.rs` `the_worker_takes_a_waiting_message_on_a_credit_model` (PostgreSQL) | ADDED |
| HOSTED-6 | Every process that starts computers knows the transcript storage. | `infra/cloud/tests/single-host.py` `test_every_process_that_starts_computers_knows_the_transcript_storage` (CI `cloud.yml`) | ADDED |

## Before you add a worker, a feature switch or a hosted-only feature, read this

- [ ] Is it in `infra/cloud/single-host/compose.yaml`, and is its switch
      wired through `deploy.py` the same way for the API and the worker?
- [ ] Does the setting decide whether a message may run? Then every process
      that takes messages needs it: `runtime.env`, never `api.env`.
- [ ] What does the user see when the switch is off? It must be a message
      on the surface where they use the feature, not a log line or a
      "not ready" that sounds temporary.
- [ ] Does any acceptance or gate run turn the switch on itself? Then it
      doesn't prove the hosted configuration. Check the real host's env
      (`docker compose ... config` without printing secrets) before reporting
      the feature as live.
- [ ] Waking a computer for the feature: confirm the wake is bounded (see
      [machine-cost.md](machine-cost.md)). Automation wakes go through
      `wake_for_automation` and are refused once the plan has ended
      (`require_workspace_plan`). A run is ordinary working-turn activity,
      after which idle sleep applies.

## Related

- [machine-cost.md](machine-cost.md): what an automation wake may cost and how it ends.
- [verification-gaps.md](verification-gaps.md): green tests with a configuration the hosts don't have.
- [silent-turn-failures.md](silent-turn-failures.md): the same "no error shown" pattern for turns.
- `internal-docs/automations.md` (Cloud setup) and `internal-docs/interns.md` (Automations).
