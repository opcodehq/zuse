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
| 2026-12-24 | staging; `swarajbachu/simple-messages-server` | A cloud computer on credits answered for its first 15 minutes, then every message failed with `inference_gateway_rejected` (401) until its connection was opened again. | The relay compared each request with the credential the connection was opened with. The computer renews that every few minutes and keeps one connection for hours. The relay now asks for the computer's own current row (INF-15). |
| 2026-12-24 | loopback stack on `7857950d8`; `swarajbachu/credit-pass-survives-sleep` | A cloud computer slept for a few seconds and woke for a message. That message and every further one on a credit or Unlimited model failed at once with `auth_failed`, until the grant ran out: measured 4 to 4.5 minutes after 1 s and 60 s asleep, nothing after 400 s. The person read `managed_inference_http_401` first and "Zuse credits could not be reached" later, because the computer's model list was refused too. Server log: "Credit grant refused", `lifecycle_changed`, every time. | The grant named the lifecycle operation it was issued under, and the server compared it with the computer's current one. A sleep and a wake each set a new operation, while the computer kept the grant in memory. The runtime means to drop it when it goes to sleep, but a computer whose first turn starts alongside its checkout has two workload brokers: the credit models use the early one, and `active.rs` clears the other. The comparison is gone; what a replaced, archived, paused, deleted or transferred computer changes is still checked (INF-16). Computers in use need no new software. Who could meet it: a computer that wakes within five minutes of its last grant, so after a sleep asked for by hand (also one a waiting message wakes at once), a usage or member limit, a forced sleep, or a repair or archive undone on the same machine. An ordinary idle sleep comes after ten quiet minutes and meets it only when the computer read its model list shortly before, which asks for a grant and does not count as work. Nothing gives a computer that stays awake a new operation. |
| 2026-12-26 | staging; `swarajbachu/credit-models-through-boundless` | Right after credit models moved to Boundless, every Intern turn on GPT-6 Luna failed within a few seconds, while its chat titles worked. | Three file tools (`read_file`, `read_artifact`, `process_output`) declare `u64::MAX` as the largest offset. That model refuses the whole request for it with a 400 that names no reason; the other three models, and the provider before, ignored it. The server drops a `maximum` above `i64::MAX` before sending (INF-17), so computers already in use need no new software, and it logs the status, model and request of every refusal, which nothing did before. |
| 2026-12-26 | staging app check 52015135542; `swarajbachu/credit-models-see-pictures` | Every credit model was treated as unable to see pictures: 0 of 19 marked in production, and 0 of 102 in the list before Boundless. A person who sent GPT-6 Luna a picture often read "I can't see it" (73 of 120 replays), and once the next model answered that open question instead of the new message. | The setting is off unless the list marks a model, and no list ever did. An unmarked model gets a note in place of the picture. The script now takes the mark from the provider's list (INF-18). Found before switching it on in production: a picture was held at its file size, up to the whole context window, and requests over 2 MB were refused, with the picture repeated in every later one. A picture is now shrunk when it arrives (INF-19), a request carries only the newest that fit (INF-20), and is held at a picture's price (INF-21). |
| 2026-12-27 | staging app check 52043904610; `swarajbachu/several-photos-in-a-chat` | A team Intern on GPT-6 Luna got a photo, and that message and the next one failed with the class `unknown`: no answer, on another model too. Two checks before it passed. | The computer's relay took at most 2 MB, and the socket behind it dropped a request over 2 MB without an answer. The agent sends up to 5 MB of pictures and the server takes 8. One copy of the photo is 1.18 MB, two are 2.36 MB, and the history is sent again with every message. Raising the server's limit in #1352 missed both. One limit for every hop now (INF-22), a request over it is answered with 413, and the app names it. The check sends two photos. |
| 2026-12-28 | `swarajbachu/keep-first-words-of-replies` | Replies of open models began in the middle: "'s Zuse" for "It's Zuse", " there! 👋" for "Hello there! 👋". | The provider's `/responses` drops the answer's part of a piece that also ends the thinking. Recorded raw, 10 replies each: GLM 5.3 Flash lost it in 5, Qwen4 35B in 7, GPT-6 Luna in 0. No request setting avoids it, and the lost words come only in the final text, too late for the live reply. Its `/chat/completions` keeps them (57 of 57 replies over all 9 open models), so open models are asked there (`crates/cloud/src/inference/chat.rs`). |
| 2026-12-24 | `swarajbachu/stopped-answers-cost-what-was-written` (ZUSE-328); in every release up to 0.30.3 and its servers | Staging: Stop about 10 s into a long answer on credits, three times; the model ran on and 6,504, 6,504 and 16,865 output tokens were charged. A Stop drops the agent's request to the loopback adapter, but the computer only forgot the request itself: the gateway connection had no way to say so, so the server's consumer never counted as gone (INF-2 held only for a consumer that is a connection of its own). | The computer tells the server `inference.cancel` with the request's id when its reader goes away before the last reply. The server lets go of that response, which cuts upstream; so does the end of the computer's connection. A consumer that goes away while the model is silent cuts it at once, not at the next word. A stopped reply is charged for its input and what was written until then, as the provider bills it to us (measured 2026-12-30: 342 output tokens counted for a reply cut after 1,179 characters, 1,500 for the whole one), and the rest of its hold is free at once. |
| 2026-12-30 | production, one customer chat on a credit model; `swarajbachu/wait-for-busy-models` | A 21-minute run on a credit model ended as "overloaded" (`model_capacity`). The provider had not refused anything. The computer had spent $7.71 in 24 hours, the next request held $2.29, and the server's own limit of $10 a computer a day refused it (`inference_computer_spend_limit`, HTTP 429). The harness kept only `http_429`, which reads as an overload. Seen on the way: a model that really is busy was asked again only twice, within a second. | The harness keeps our own codes and says which limit was reached (INF-26). A busy model is waited for (INF-25). On 2027-01-01 the computer's own limit went: an account may use its $50 a day in one chat. |
| 2026-12-30 | production, every chat on a credit model since credits began; `swarajbachu/charge-cached-text-at-cached-price` | One chat was charged $8.64 for requests that cost us $1.77, and ran into the daily limit because of it. | The provider keeps a chat's text by itself: 94 to 97% of the input was read from its cache. The server's accounting read only `input_tokens` and `output_tokens`, and charged all input as new text. The provider's request log showed it. Each part of the input now has its own price (INF-27). |
| 2026-12-30 | staging, real app, before release; `swarajbachu/next-server-and-computer-software` | A stopped answer was charged $0.0028 and billed to us at $0.0007. | A cut reply has no last event that says what it used, so the server counted its bytes. Four bytes a token is too many tokens for plain English and for JSON, and nobody knew that another chat had put the instructions in the provider's cache. The provider has a bill for each request 0.3 to 3 seconds after the cut, and the charge is now that bill (INF-24). |
| 2026-12-30 | staging, real app, before release; `swarajbachu/release-0-31-0` | A stopped answer was charged $0.00026 and billed to us at $0.00057. | The bill was asked for next to the models' address. On staging the provider keeps bills on another host, so every reading answered 404 and the charge fell back to what was written. The test served both from one address. The bills' address now comes from the provider's API setting, and the test keeps it apart from the models' (INF-24). |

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
| INF-15 | A computer's credit request is judged by the computer as it is now (its generation, its disk, its current credential), never by the credential its connection was opened with. A replaced or released computer is still refused. | `crates/cloud/src/runtime/workload_secrets/tests.rs` `credits_follow_the_computer_not_the_opening_of_its_connection` (PostgreSQL) | ADDED |
| INF-16 | A computer's credit grant lasts through a sleep and a wake until it expires. A computer that is asleep, archived, deleted, under repair, replaced, restored (once or twice), given a new key, or moved to another account or creator is refused with the same grant. A grant keeps carrying the lifecycle operation, which an older server compares after a rollback. | `crates/cloud/src/runtime/workload_secrets/tests.rs` `a_pass_lasts_through_a_sleep_but_not_past_its_computer`, run by `workload_vault_is_encrypted_scoped_versioned_and_recipient_fenced` (PostgreSQL) | ADDED |
| INF-17 | A tool schema's `maximum` above `i64::MAX` is not sent to the model provider; every other limit is. | `crates/cloud/src/inference/tests.rs` `a_limit_too_large_to_mean_anything_is_not_sent_upstream` | ADDED |
| INF-18 | The generated credit model list marks every model the provider says can see pictures. | `infra/cloud/tests/credit-models.py` `test_a_model_that_sees_pictures_is_marked` | ADDED |
| INF-19 | A picture is made small once, when it arrives: at most 2048 pixels a side and about 1 MB, upright, and unchanged when it already fits. | `crates/harness/src/picture.rs` tests | ADDED |
| INF-20 | A credit request carries the newest pictures up to 5 MB; an older one leaves a note with its path. The server takes 8 MB. | `crates/harness/src/transport/tests.rs` `a_credit_request_carries_only_the_newest_pictures_that_fit` | ADDED |
| INF-21 | A picture reserves credit for a picture, not for its file size. | `crates/cloud/src/inference/tests.rs` `a_photo_is_held_at_the_price_of_a_picture_not_of_its_file` | ADDED |
| INF-22 | A model request of `INFERENCE_LIMIT` bytes passes every hop between the agent and the server and fits one frame of the server's socket. A larger one is refused with 413, never dropped. | `crates/cloud-runtime/src/supervisor.rs` `the_largest_model_request_reaches_the_server_and_a_larger_one_is_refused` | ADDED |
| INF-23 | A reply shows the first words of the answer when the provider sends them in the same piece as the end of the thinking. Open models of this provider are asked over `/chat/completions`; the computer sees the `/responses` events it knows, one ending and one charge. | `crates/cloud/src/inference/tests.rs` `a_reply_over_chat_keeps_its_first_words_and_is_charged_once`, `a_chat_reply_ends_the_same_way_for_every_chunk_layout`, `a_conversation_keeps_its_shape_over_chat`, `only_open_models_of_the_faulty_provider_are_asked_over_chat` | ADDED |
| INF-24 | A Stop on the computer cuts the model's request, whether the model is writing or silent. It is charged what the provider billed us for it, read from the bill moments after the cut; without a bill, only what was written, counted low. Never above its hold; nothing when nothing was written, and never on the plan. A reply whose reader was lost (the connection ended, or it took nothing) is charged nothing. Both free the rest of the hold at once. A reply that was read whole is never cancelled. | `crates/rpc/src/cloud.rs` `organization_guest_refuses_a_viewer_without_dropping_the_computer` (the cancel is said, and only for a reply not read whole); `crates/cloud/src/inference/tests.rs` `a_cancel_from_the_computer_or_its_connections_end_stops_upstream`, `a_consumer_gone_while_the_model_is_silent_stops_upstream_at_once`, `a_stopped_reply_costs_what_the_provider_billed`; fast flow 28 | ADDED |
| INF-5 | The gateway's inference reply send waits for the runtime socket rather than dropping a frame after a short timeout. | MISSING. Spec: in `crates/cloud/src/gateway.rs` tests, attach a runtime peer whose socket channel is full for 15 s, serve an inference reply, and assert the reply still arrives complete once the socket drains. | MISSING |
| INF-25 | A busy model (429 rate limit, 503, 529, "overloaded") is asked again after 1, 2, 4, 8, 16 and then every 30 seconds for up to five minutes, with "The model is busy. Trying again…" on the working line. The server releases the hold and names it `inference_upstream_busy`. A limit that lasts longer (a plan's, a day's, a `Retry-After` over five minutes) is never waited for. | `crates/harness/tests/broker.rs` `a_busy_model_is_waited_for`; `crates/cloud/src/inference/tests.rs` `only_refusals_that_admitted_nothing_are_rejections` | ADDED |
| INF-26 | Our own daily credit limit says what it is. It is never shown as an overloaded model. One computer may use all of it. | `crates/harness/src/transport/mod.rs` `refusals_keep_only_known_codes`; `crates/engine/src/harness_models/tests.rs` `our_own_daily_limit_is_never_called_an_overload`; `crates/cloud/src/runtime/workload_secrets/tests.rs` (the ceiling) | ADDED |
| INF-27 | Text the provider kept from an earlier request is charged at its price for kept text. The hold covers a request of which nothing was kept. | `crates/cloud/src/inference/tests.rs` `kept_text_is_charged_at_the_price_of_kept_text`; `infra/cloud/tests/credit-models.py` `test_kept_text_has_its_own_price` | ADDED |

## Before you touch the inference relay, the gateway or the runtime socket, read this

- Never tie the computer's gateway socket to a startup phase. A phase that
  ends parks its socket (`supervisor::serve` with `park`) and the next one
  carries it on; only shutdown, a fence or expired credentials close it.
- A managed request may be replayed only before anything was shown, and only
  after a transport failure (`zuse_harness::broker::transport_failure`).
- Never tie what a computer keeps in memory to a lifecycle operation. Every
  sleep and every wake is a new one, and memory survives both. Compare what
  makes it another computer: generation, epoch, key, owner.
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
