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
| 2026-12-17 | `swarajbachu/relay-never-drops-billed-stream` (cause found by the #1047 investigation) | The server relay forwarded chunks through an 8-slot channel with a 1 s send timeout. When the consumer fell behind for one second, forwarding stopped for good while the relay kept reading upstream to the end and charged the verified usage: the user paid for a reply they never received, and the turn errored. Behind it, the gateway gave each reply frame 10 s on the runtime socket, and the computer kept 8 frames per request with `try_send`, so a briefly busy computer lost its reply at either hop too. | Backpressure on every hop: the relay waits for its consumer (`CONSUMER_IDLE`, 120 s), the gateway waits on the socket for the same limit, the computer buffers 512 frames (about 8 MiB). A consumer that is really gone (disconnected, or idle past the limit) cancels upstream; without terminal usage the request reconciles and its hold is released, so undelivered output is never charged. |
| 2026-12-20 | `swarajbachu/plan-only-unlimited-models` (plus a config rollout) | An account with the unlimited add-on saw every Kimi model marked Credits. The plan covers only one Kimi model (Kimi K3.1 Pro), which the catalog did not list because the credits upstream cannot run it with tools and has no price for it. Only three of the nine covered open models were allow-listed, so GLM-5.3, MiMo V2.6 Flash and DeepSeek V4.1 Flash 1214 also showed Credits. | Config: allow-list every covered open model and add DeepSeek V4.1 Flash 1214. Code: catalog entries can be `planOnly`, listed and run only for accounts whose plan covers them and never sent to credits. |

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

## Fixes that worked / fixes that didn't

Worked (this change, to be verified on staging):

- Backpressure end to end, with one generous idle limit for a truly dead
  consumer, and cancellation of upstream when the consumer is gone.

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
| INF-8 | A plan-only model is listed (picker and runtime model list) and runs only for an account whose plan covers it; without one, or when the plan is down, it is hidden and refused before admission, never sent to credits. | `crates/cloud/src/inference/tests.rs` `plan_only_models_are_offered_and_run_only_on_a_covering_plan`, `plan_only_defaults_off_and_round_trips` | ADDED |
| INF-5 | The gateway's inference reply send waits for the runtime socket rather than dropping a frame after a short timeout. | MISSING. Spec: in `crates/cloud/src/gateway.rs` tests, attach a runtime peer whose socket channel is full for 15 s, serve an inference reply, and assert the reply still arrives complete once the socket drains. | MISSING |

## Before you touch the inference relay, the gateway or the runtime socket, read this

- Never drop a reply because the next hop is slow. Wait, with one generous
  idle limit for a dead consumer.
- When the consumer is gone, cancel upstream; do not keep generating to
  collect usage. Charges come only from terminal usage the consumer received.
- A cancelled request has no authoritative usage: it reconciles and releases.
  Never convert an estimate into a charge.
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
