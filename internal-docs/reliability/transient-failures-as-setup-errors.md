# Brief outages told people to set up or reconnect again

When Zuse's own server is briefly busy or slow, the failure must read as
"try again in a moment". Twice it read as a setup problem instead, and a
fully set-up person was sent to redo setup or reconnect a healthy connection.

## Symptom (what the user saw)

- Run on picker: Cloud showed "Not ready" with "Cloud computers are not ready
  for this account yet. Open Cloud setup, or ask your administrator to finish
  the managed environment." The account was set up; the cloud context read had
  failed (server briefly unavailable, request timed out). (2026-12-19.)
- Agent plugin calls: "Plugin request failed (plugin_app_evaluation_failed).
  Check Plugins in the workspace this chat belongs to." The provider was
  reachable; our server stalled. The executor logged
  `AppEvaluationFailed` with `mcp.reason = "network"`. (2026-12-19.)

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-19 | `swarajbachu/honest-cloud-load-errors` | A failed cloud context read left the context empty, and readiness derived from the empty JSON said "not ready". | The context load state is explicit (Loading, Loaded, Failed with backoff). Failed shows "Unreachable · Retry" and retries; only a loaded context can say not ready. |
| 2026-12-19 | `swarajbachu/honest-cloud-load-errors` | Egress proxy refusals and timeouts inside the executor surfaced as `plugin_app_evaluation_failed` (400), whose help text says to check Plugins. | The executor reports `busy` when a request failed on our side; the API returns `plugins_busy` (503); desktop and runtime say "Plugins are busy right now; try again in a moment." |

## Root causes

1. **Absence of data was read as a fact.** An empty context JSON and a server
   answer of "no ready providers" produced the same value.
2. **Our failures were attributed to the provider.** The executor's network
   errors don't say who failed, and the generic code's help text points at
   the connection.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| TRANS-1 | Only a loaded cloud context can make the Run on picker say Cloud isn't ready; a failed or pending read shows Unreachable or Connecting and never offers Cloud setup. | `crates/ui/src/pickers/cloud/reach.rs` tests; `crates/ui/src/cloud_destination.rs` `failed_or_pending_reads_never_read_as_not_set_up` | ADDED |
| TRANS-2 | A failed context read retries by itself with backoff, and on picker open or Retry. | `reach.rs` `retries_back_off_then_wait_for_the_user` (backoff only; the timer wiring is not unit-tested) | ADDED |
| TRANS-3 | Plugin failures on Zuse's side (busy, timeout, executor or database down) surface as a retryable code whose message never says to reconnect; provider auth failures still do. | `crates/protocol/src/plugins.rs` `only_our_side_plugin_failures_are_transient`; `crates/plugins/src/tests.rs` `database_rejections_explain_server_faults`; `crates/cloud/src/plugins/executor.rs` `our_side_failures_are_busy_not_app_evaluation`; `packages/executor-v2/src/errors.test.ts` | ADDED |

## Before you touch error text or load states, read this

- Model "not loaded" and "failed to load" as states, not as an empty value
  that downstream code reads as an answer.
- Help text that sends people to setup or to reconnect is only for errors a
  server or provider actually reported about setup or credentials.
