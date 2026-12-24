# Inference relay: replies dropped for being slow, and charged anyway

A credit-model reply travels upstream → server relay
(`crates/cloud/src/inference/mod.rs`) → gateway (`crates/cloud/src/gateway.rs`,
`inference::relay::serve`) → the computer's runtime socket
(`crates/rpc/src/cloud.rs`, `crates/rpc/src/cloud_inference.rs`) → the
loopback adapter (`crates/cloud-runtime/src/inference_relay.rs`) → the native
harness. Every hop used to treat a slow next hop as a gone one.

## Symptom (what the user saw)

- A cloud turn on a credit model failed after a few seconds with "Model
  request failed (managed_inference_stream_interrupted)". The server had read
  the whole reply from upstream and charged the full usage. (2026-12-17,
  staging: a new cloud Intern's introduction, `workspace_99c1ccb0`, 8.8 s into
  the stream, while the new computer was staging a harness bundle and
  uploading transcripts on the same socket.)
- Nothing on screen explained it, and the next message of an Intern never came
  (silent turn failures, recorded on `swarajbachu/intern-threads-start-on-cloud`).

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-20 | `swarajbachu/local-unlimited-models` | A new chat on the owner's own computer listed "Kimi K3 · Credits". A credit model picked on a Cloud canvas stayed as the draft pick when the canvas went local without `leave_cloud` (workspace scope or account change, subscription lapse, canvas restore), and `resolve_model_id` kept a draft id "listed or not", so the menu showed it as the selected row with its Credits badge. | One placement rule (`model_offer::offered`) applied by both pickers, the draft fallback, the engine and the server; the server refuses local credit requests. |
| 2026-12-17 | `swarajbachu/relay-never-drops-billed-stream` (cause found by the #1047 investigation) | The server relay forwarded chunks through an 8-slot channel with a 1 s send timeout. When the consumer fell behind for one second, forwarding stopped for good while the relay kept reading upstream to the end and charged the verified usage: the user paid for a reply they never received, and the turn errored. Behind it, the gateway gave each reply frame 10 s on the runtime socket, and the computer kept 8 frames per request with `try_send`, so a briefly busy computer lost its reply at either hop too. | Backpressure on every hop: the relay waits for its consumer (`CONSUMER_IDLE`, 120 s), the gateway waits on the socket for the same limit, the computer buffers 512 frames (about 8 MiB). A consumer that is really gone (disconnected, or idle past the limit) cancels upstream; without terminal usage the request reconciles and its hold is released, so undelivered output is never charged. |
| 2026-12-21 | `swarajbachu/first-turn-survives-startup-reconnect` | Prod, the first turn of a brand-new cloud computer on Kimi K3.1 Pro (Unlimited plan) failed after 2.5 s with "Model request failed (managed_inference_stream_interrupted)" before showing anything. The computer serves its gateway twice during startup: once while it prepares (so a fast-start first turn can run) and again once enrolled. When preparation finished, `apps/cloud-runtime/src/main.rs` ended the preparation cycle (`cycle.cancel()`); the supervisor's socket token was a child of that cycle, so the runtime sent its own WebSocket Close (server: `role="runtime" reason="peer_closed"`), the in-flight relay request died with it (`inference_consumer_gone`), and the serving supervisor dialled a new socket 3 s later. | The preparation supervisor parks its live socket and the serving supervisor carries it on (`supervisor::Link`), so enrolling never closes a working socket. Managed requests now retry a transport failure that happened before any output, at most twice with the broker's backoff. |
| 2026-12-20 | `swarajbachu/plan-only-unlimited-models` (plus a config rollout) | An account with the unlimited add-on saw every Kimi model marked Credits. The plan covers only one Kimi model (Kimi K3.1 Pro), which the catalog did not list because the credits upstream cannot run it with tools and has no price for it. Only three of the nine covered open models were allow-listed, so GLM-5.3, MiMo V2.6 Flash and DeepSeek V4.1 Flash 1214 also showed Credits. | Config: allow-list every covered open model and add DeepSeek V4.1 Flash 1214. Code: catalog entries can be `planOnly`, listed and run only for accounts whose plan covers them and never sent to credits. |
| 2026-12-24 | `swarajbachu/stop-cuts-the-credit-request` (ZUSE-328); in every release up to 0.29.4 and its servers | Staging: Stop about 10 s into a long answer on credits, three times; the model ran on and 6,504, 6,504 and 16,865 output tokens were charged. A Stop drops the agent's request to the loopback adapter, but the computer only forgot the request itself: the gateway connection had no way to say so, so the server's consumer never counted as gone (INF-2 held only for a consumer that is a connection of its own). | The computer tells the server `inference.cancel` with the request's id when its reader goes away before the last reply. The server lets go of that response, which cuts upstream; so does the end of the computer's connection. A consumer that goes away while the model is silent cuts it at once, not at the next word. |

## Root causes

1. **A timeout was used as a liveness check.** "Did not take a chunk within
   1 s" was read as "consumer gone", but a slow consumer is the normal case on
   a computer that is starting up or on a busy socket.
2. **Forwarding and billing were decoupled the wrong way round.** The relay
   kept reading upstream after it stopped forwarding, to collect usage. That
   charged for output nobody received and paid upstream for generation that
   was already lost.
3. **Each hop bounded its buffer on its own.** The server, gateway and
   computer each picked a small bound and dropped on overflow, so the weakest
   hop decided.
4. **Startup cycled a working socket.** The gateway socket's lifetime was
   tied to the startup phase that dialled it, not to whether it still worked.
   Ending the preparation phase closed it, and any reply relayed over it was
   lost. A managed request then failed the turn at once, because it skipped
   the broker's transport retry to avoid double charges, even though nothing
   had been shown and an abandoned request is not charged (INF-2).

## Fixes that worked / fixes that didn't

Worked (this change, to be verified on staging):

- Backpressure end to end, with one generous idle limit for a truly dead
  consumer, and cancellation of upstream when the consumer is gone.
- Carrying the live gateway socket across the end of startup, and retrying a
  managed request whose transport failed before any output (2026-12-21, to
  be verified on staging with a new cloud computer's first turn).

Didn't:

- "Continue reading upstream after a disconnect or backpressure, to account
  for it" (the earlier policy in `internal-docs/managed-inference.md`). It
  turned a slow consumer into a failed, charged turn.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| INF-1 | A consumer that only reads slowly still receives the whole reply, and the verified usage is charged only after that. | `crates/cloud/src/inference/tests.rs` `a_slow_consumer_still_gets_the_whole_stream` | ADDED |
| INF-2 | A consumer that disconnects cancels upstream, and nothing is charged for output it did not receive. | `crates/cloud/src/inference/tests.rs` `a_dropped_consumer_stops_upstream_and_is_not_charged` | ADDED |
| INF-3 | A consumer idle past the limit counts as gone: upstream is cancelled, the reply ends in an error, nothing is charged. | `crates/cloud/src/inference/tests.rs` `a_consumer_idle_past_the_limit_cancels_upstream` | ADDED |
| INF-4 | The computer buffers every frame of a long reply for a consumer that is only slow. | `crates/rpc/src/cloud_inference.rs` `a_slow_consumer_finds_every_reply_frame_buffered` | ADDED |
| INF-6 | A closed or unknown model never runs on the unlimited plan, and a plan request is never charged credits. | `crates/cloud/src/boundless/tests.rs` `closed_models_are_never_plan_covered`, `coverage_is_the_allow_list_narrowed_by_the_live_list`; `crates/cloud/src/inference/tests.rs` `plan_covered_models_run_on_the_plan_uncharged_and_the_rest_on_credits` | ADDED |
| INF-7 | Only an account with a live add-on gets plan routing or Unlimited marks; a billing hold moves it back to credits. | `crates/cloud/src/boundless/tests.rs` `boundless_control_addon_lifecycle_and_outbox_sync` (Postgres, ignored without `ZUSE_CLOUD_TEST_DATABASE_URL`) | ADDED |
| INF-8 | A chat on the user's own computer never offers or runs a credit model; it offers an Unlimited model only with the live add-on, and the server serves it only on the plan (a credit request is refused before anything is held). | `crates/protocol/src/model_offer.rs` tests; `crates/cloud/src/inference/tests.rs` `local_requests_run_only_on_the_plan_and_never_on_credits`, `the_local_catalog_lists_only_models_the_add_on_covers`; `crates/ui/src/pickers.rs` `this_computer_lists_no_credit_models_but_the_unlimited_ones`; `crates/ui/src/pickers/run_selection.rs` `a_credit_pick_never_carries_over_to_a_chat_on_this_computer` | ADDED |
| INF-9 | A closed model never reaches the plan upstream from a cloud computer or the user's own computer, and is never marked Unlimited. | `crates/cloud/src/inference/tests.rs` `closed_models_never_reach_the_plan_from_anywhere`; `crates/protocol/src/model_offer.rs` `closed_models_are_never_plan_eligible` | ADDED |
| INF-10 | Version skew: a newer app on a server without the local routes lists no Unlimited models locally; an older app never reaches credits from a device (member sessions are refused on the cloud computer route). | `crates/engine/src/harness_managed.rs` `an_older_server_without_local_routes_lists_no_unlimited_models`; `crates/cloud/src/inference/tests.rs` `a_member_session_never_reaches_the_cloud_computer_inference_route`; `crates/ui/src/pickers.rs` `without_the_add_on_this_computer_lists_no_credit_model_at_all` | ADDED |
| INF-11 | A plan-only model is listed (cloud picker, local list and runtime model list, all through `model_offer::offered`) and runs only for an account whose plan covers it; without one, or when the plan is down, it is hidden and refused before admission, never sent to credits. | `crates/cloud/src/inference/tests.rs` `plan_only_models_are_offered_and_run_only_on_a_covering_plan`, `plan_only_defaults_off_and_round_trips` | ADDED |
| INF-12 | Finishing a cloud computer's startup never closes a working gateway socket: the preparation supervisor parks it and the serving supervisor carries it on, so a relay request in flight completes and no second socket is dialled. | `crates/cloud-runtime/src/supervisor.rs` `finishing_preparation_hands_the_live_socket_on_with_its_relay_request`; `crates/cloud/tests/postgres.rs` `rust_cloud_provider_grant_reaches_claude_without_persisting_secret_and_fences_revocation` runs the first command on the connection made during preparation (it still accepts the close-and-reconnect of runtimes released before this, for the old-runtime suite) | ADDED |
| INF-13 | A managed request whose stream fails in transport (`stream_interrupted`, `model_connection_failed`, `model_headers_timeout`, `model_stream_timeout`, 502/503/504) before any text or thinking was shown is retried, at most twice, with the broker's backoff. | `crates/engine/src/harness_models/tests.rs` `a_managed_stream_cut_before_any_output_is_retried_and_succeeds`, `managed_wire_forwards_tools_and_retries_only_transport_failures` | ADDED |
| INF-14 | A managed request is never retried after output was shown, and a refusal (payment, usage cap, member limit, sign-in) is never retried, even behind a gateway status. | `crates/engine/src/harness_models/tests.rs` `a_managed_stream_cut_after_output_is_not_retried`, `managed_refusals_are_not_retried_and_transport_retries_are_bounded` | ADDED |
| INF-15 | A Stop on the computer cuts the model's request, whether the model is writing or silent, and what was not verified by a terminal usage is not charged. A reply that was read whole is never cancelled. | `crates/rpc/src/cloud.rs` `organization_guest_refuses_a_viewer_without_dropping_the_computer` (the cancel is said, and only for a reply not read whole); `crates/cloud/src/inference/tests.rs` `a_cancel_from_the_computer_or_its_connections_end_stops_upstream`, `a_consumer_gone_while_the_model_is_silent_stops_upstream_at_once`; fast flow 27 | ADDED |
| INF-5 | The gateway's inference reply send waits for the runtime socket rather than dropping a frame after a short timeout. | MISSING. Spec: in `crates/cloud/src/gateway.rs` tests, attach a runtime peer whose socket channel is full for 15 s, serve an inference reply, and assert the reply still arrives complete once the socket drains. | MISSING |

## Before you touch the inference relay, the gateway or the runtime socket, read this

- Never tie the computer's gateway socket to a startup phase. A phase that
  ends parks its socket (`supervisor::serve` with `park`) and the next one
  carries it on; only shutdown, a fence or expired credentials close it.
- A managed request may be replayed only before anything was shown, and only
  after a transport failure (`zuse_harness::broker::transport_failure`).
- Never drop a reply because the next hop is slow. Wait, with one generous
  idle limit for a dead consumer.
- When the consumer is gone, cancel upstream; do not keep generating to
  collect usage. Charges come only from terminal usage the consumer received.
- A hop that carries several replies on one connection must say when one of
  them lost its reader (`inference.cancel`). Its connection stays up, so
  nothing else tells the next hop.
- A computer or a server from before `inference.cancel` runs a stopped answer
  to its end, charged as verified. Both must have it.
- A cancelled request has no authoritative usage: it reconciles and releases.
  Never convert an estimate into a charge.
- Which models a chat may offer and run is decided only by
  `zuse_protocol::model_offer::offered` (placement, model, Unlimited, plan-only). Never
  filter credit models by prefix in a new place.
- Where a request runs (unlimited plan or credits) is decided only in
  `Inference::route`. Never send a model to the plan upstream from anywhere
  else, and never send a closed model there: Boundless bills those to the
  team at list price.
- Known trade-off: a computer that drops the stream just before the terminal
  frame gets that reply free. The admission spend limits still count the full
  estimate of a request in reconciliation until its hold expires, which bounds
  repeated use.

## Related

- silent-turn-failures.md (on `swarajbachu/intern-threads-start-on-cloud`): the interrupted turn was
  also invisible to the user.
- `internal-docs/managed-inference.md`: billing rules for verified and missing
  usage.
