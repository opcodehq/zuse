# Brief outages told people to set up or reconnect again

When Zuse's own server is briefly busy or slow, the failure must read as
"try again in a moment". Twice it read as a setup problem instead, and a
fully set-up person was sent to redo setup or reconnect a healthy connection.

## Symptom (what the user saw)

- Run on picker: Cloud showed "Not ready" with "Cloud computers are not ready
  for this account yet. Open Cloud setup, or ask your administrator to finish
  the managed environment." The account was set up; the cloud context read had
  failed (server briefly unavailable, request timed out). (2026-12-19.)
- Model and access picker: picking a model or effort (for example Sonnet 5
  High) for an existing chat did nothing, and the composer showed "Chat
  choices unavailable · Connect to the execution host and refresh saved chat
  choices before changing them." with Refresh access. The chat's computer was
  asleep, waking or reconnecting, or its saved choices had not been read yet
  after switching chats. (2026-12-21, reported repeatedly by the owner.)
- Agent plugin calls: "Plugin request failed (plugin_app_evaluation_failed).
  Check Plugins in the workspace this chat belongs to." The provider was
  reachable; our server stalled. The executor logged
  `AppEvaluationFailed` with `mcp.reason = "network"`. (2026-12-19.)

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-19 | `swarajbachu/honest-cloud-load-errors` | A failed cloud context read left the context empty, and readiness derived from the empty JSON said "not ready". | The context load state is explicit (Loading, Loaded, Failed with backoff). Failed shows "Unreachable · Retry" and retries; only a loaded context can say not ready. |
| 2026-12-21 | `swarajbachu/model-pick-never-refused` | `stage_chat_configuration` refused every model, effort, access or plan pick while the chat's saved choices were unconfirmed (no engine, computer asleep, waking or reconnecting, watch read failed, chat just switched), and showed a notice telling the user to connect and refresh. | A pick is never refused for that: it becomes the chat's desired configuration at once (picker shows it, the next send carries it), waits in the existing `Pending` entry with no write in flight, survives a connection change, and is written by the existing read-then-compare-set save as soon as the watch confirms the host. The user's pick lands field by field on top of what another device saved. A write whose first read fails waits again instead of turning uncertain. Only a write already sent with an unknown outcome keeps the never-replay rule. The refusal and its notice, and the access menu's Refresh row, are deleted. |
| 2026-12-19 | `swarajbachu/honest-cloud-load-errors` | Egress proxy refusals and timeouts inside the executor surfaced as `plugin_app_evaluation_failed` (400), whose help text says to check Plugins. | The executor reports `busy` when a request failed on our side; the API returns `plugins_busy` (503); desktop and runtime say "Plugins are busy right now; try again in a moment." |
| 2026-12-24 | `swarajbachu/preparation-owns-its-git-lock`; found by fast flow 7 | A new Intern's computer stayed on "Starting" for 7 minutes, until the test gave up. Preparing its repository failed once (`index.lock: File exists`) and by design nothing tries again. The engine takes a snapshot of the checkout when a turn starts, also while the computer still prepares it; its `git status` took the index lock at the moment preparation ran `git switch`. In 0.28.0 to 0.29.4 too. | The engine's git reads run without optional locks, in the one function that runs them, so `status` never takes the lock and one that is killed leaves none behind. `git diff` ignores that setting: it still takes the lock for a moment when a file has a new time and the same content. TRANS-5. A lock left by a computer that stopped during its own `git switch` failed every Retry; Retry now removes it once its owner is certainly dead. TRANS-6. |
| 2026-12-24 | `swarajbachu/intern-shows-failed-setup`; found with the git lock fault (TRANS-5) | An Intern whose computer failed a preparation step said "Computer starting" for good, with no reason and no way on. The page read only the computer's `state`, which stays `setup` after a failed step until somebody retries; the chat's computer menu read the failed step from the same row. The network text also promised that the message "is sent once setup finishes", which isn't so once the agent has it. | `ComputerStatus::of` reads the failed step, and the page shows the computer menu's own reason with Retry (the same runtime restart). The network text says the message is kept and can be sent again. TRANS-8. |
| 2026-12-24 | `swarajbachu/claude-stop-drops-waiting-message`; found by reading | The identity service takes each refresh token once. A renewal of the Zuse sign-in ran inside the request that needed it, so a Stop, or the three seconds a model list waits, could drop it after the token was used up and before the new one was saved. The person was signed out. | The renewal runs as its own task and finishes (TRANS-9). The GitHub App token in `crates/engine/src/github_http.rs` has the same weakness, still open. |
| 2026-12-25 | `swarajbachu/stopped-opening-is-ready`; found in the app, reported by the owner before | "+" in a cloud chat showed "Chat choices unavailable. Could not read saved chat choices: cannot reach device..." with Refresh access until the first message. The new conversation is on the computer only from that message; until then its row carries `cloud:<workspace>` as its device, which no engine can reach, and the watch of saved choices asked for it every 2 seconds. The fixes before this one were about a pick (TRANS-4), about Send waiting and about an ended connection; none looked at a conversation that isn't on its computer yet. The new tab also started from the row the first chat was opened with, so a ready computer read as "provisioning". | Nobody asks for the saved choices of a conversation its computer doesn't have yet (TRANS-10). A new tab starts from the computer's current row. |
| 2026-12-27 | `swarajbachu/github-busy-is-not-denied` | On 26 Dec, after hours of repeated GitHub reads (EGRESS-21), one account's requests were refused as missing access to the repository. GitHub's own answer was not kept, so its request limit is the likely cause, not a proven one. | GitHub refuses a request over its limit with the same 403 it uses for "no access". The server read every 403 as missing access. | A 429, or a 403 that carries a limit (a wait, nothing left, or the words), is "GitHub is unavailable, try again" for every request, and is logged with GitHub's wait (TRANS-11). |

## Root causes

1. **Absence of data was read as a fact.** An empty context JSON and a server
   answer of "no ready providers" produced the same value.
2. **Our failures were attributed to the provider.** The executor's network
   errors don't say who failed, and the generic code's help text points at
   the connection.
3. **A state that settles by itself was made the user's job.** The chat
   configuration owner required a confirmed read before accepting a pick, so
   every sleep, wake, reconnect or chat switch turned into a refusal with
   "connect and refresh", although the save already reads the host's current
   choices before writing and the send already carries the picker's choice.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| TRANS-1 | Only a loaded cloud context can make the Run on picker say Cloud isn't ready; a failed or pending read shows Unreachable or Connecting and never offers Cloud setup. | `crates/ui/src/pickers/cloud/reach.rs` tests; `crates/ui/src/cloud_destination.rs` `failed_or_pending_reads_never_read_as_not_set_up` | ADDED |
| TRANS-2 | A failed context read retries by itself with backoff, and on picker open or Retry. | `reach.rs` `retries_back_off_then_wait_for_the_user` (backoff only; the timer wiring is not unit-tested) | ADDED |
| TRANS-3 | Plugin failures on Zuse's side (busy, timeout, executor or database down) surface as a retryable code whose message never says to reconnect; provider auth failures still do. | `crates/protocol/src/plugins.rs` `only_our_side_plugin_failures_are_transient`; `crates/plugins/src/tests.rs` `database_rejections_explain_server_faults`; `crates/cloud/src/plugins/executor.rs` `our_side_failures_are_busy_not_app_evaluation`; `packages/executor-v2/src/errors.test.ts` | ADDED |
| TRANS-4 | A model, effort, access or plan pick for an existing chat is never refused because its computer is away or its saved choices are unconfirmed. The pick is shown at once, no notice appears, it survives a connection change, it is saved once the host is confirmed (on top of other devices' fields), and a message held meanwhile runs on the picked model. | `crates/ui/src/chat_configuration.rs` `native_config_pick_while_unconfirmed_is_kept_shown_and_saved_once_confirmed`; `crates/ui/src/composer/send_plan.rs` `a_model_picked_while_the_computer_is_away_runs_the_next_message`; `crates/ui/src/composer/permissions.rs` `permission_choice_persists_globally_and_applies_to_an_offline_chat` | ADDED |
| TRANS-5 | The engine's snapshot at a turn's start and its other `git status` calls never take a checkout's index lock, so they can't fail a git command that preparation or an agent runs at the same time. | `crates/engine/src/diff_sync/turn_snapshot.rs` `a_turn_snapshot_never_takes_the_checkouts_index_lock` | ADDED |
| TRANS-6 | A retried preparation removes git's leftover locks only when no git process runs on the computer and the lock is still the same file; a lock whose owner may be alive stays. | `crates/cloud-runtime/src/repository.rs` `retry_clears_a_dead_gits_lock_and_never_a_live_ones`; `crates/cloud-runtime/src/repository/leftover_locks.rs` tests | ADDED |
| TRANS-7 | A preparation cut off while its `git switch` was rewriting files can be retried. Today the checkout is then "not clean" and every Retry fails with `runtime_repository_checkout_not_clean`. Test to write: journal not ready, a tracked file half written, no `ready` receipt; the next attempt finishes without losing a file somebody else put there. | none | MISSING |
| TRANS-8 | An Intern's page never says its computer is starting while a preparation step has failed: it gives the reason and, to its owner, Retry. | `crates/protocol/src/interns.rs` status test; `crates/ui/src/shell/remote_workspaces.rs` `an_interns_page_says_why_its_computer_failed_and_retries` | ADDED |
| TRANS-9 | A renewal of the Zuse sign-in finishes and is saved even when the request that asked for it goes away. | On `swarajbachu/claude-stop-drops-waiting-message`: `crates/engine/src/account.rs` `abandoning_a_renewal_cannot_discard_a_rotated_refresh_token`. Not verified in the real app. | ADDED with that branch |
| TRANS-10 | A cloud conversation that isn't on its computer yet has no saved choices: they are not asked for and nothing is shown about them. A pick is kept, shown and saved once the computer lists the conversation. A new conversation starts from what is known of the computer now. | `crates/ui/src/chat_configuration.rs` `native_config_of_a_chat_not_on_its_computer_yet_is_not_asked_for`; `crates/ui/src/shell/cloud_conversation.rs` `a_new_conversation_starts_from_the_computers_current_state`. Not verified in the real app. | ADDED |
| TRANS-11 | GitHub's request limit is never told to a person as missing access. | `github::native::scoped_token_failure_tests::a_reached_request_limit_is_not_missing_access` | ADDED |

## Before you touch error text or load states, read this

- Model "not loaded" and "failed to load" as states, not as an empty value
  that downstream code reads as an answer.
- Help text that sends people to setup or to reconnect is only for errors a
  server or provider actually reported about setup or credentials.
- A user's choice made while something is loading, asleep or reconnecting is
  kept as the desired state and applied when the data arrives. Never refuse
  it with "connect and refresh"; reuse the owner's pending queue instead of a
  second mechanism.
