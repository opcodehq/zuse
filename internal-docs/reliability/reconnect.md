# Cloud reconnect: reliability record

This record covers the bug class where a cloud chat says "Reconnecting", loses its tools, flickers, or makes the user press Reconnect. It sets out:

- what has been tried, and whether it worked;
- why connections actually drop, ranked with numbers;
- the invariants that keep the class from coming back, each with the test that guards it.

Last updated 2026-12-21 (cloud computer connection survives account blips); the cause analysis below is against main `1af4919c9` as of 2026-12-17.

## Before you touch this code, read this

1. **The desktop has one dialer.** `crates/engine/src/cloud/environment.rs` (`run`) is the only code on the desktop that opens a cloud computer's gateway socket. Everything else waits for its `ready` status and asks it to retry: chat links (`crates/ui/src/state/cloud_connection.rs`, `remote_connection.rs`), the availability machine (`shell/cloud_conversation/availability.rs`) and watches. Never add a timer that dials, replaces or "refreshes" the socket anywhere else. Test: `only_the_controller_dials_a_cloud_computer`.
2. **A retry never replaces a socket other links are using, unless that socket is proven broken.** That rule is the `failedEpoch` check and the health probe. A probe that can never be answered proves nothing (see team computers below).
3. **Close codes are a contract.** Before adding a close, check the table in "Close paths" and log it once at the gateway.
   - A deploy closes with 1012 and releases the lease.
   - A pause closes with 4103.
   - A fence or archive closes with 4101.
4. **Silence is handled only by keepalive.** Both ends use `zuse_protocol::cloud_gateway::{PING_EVERY, SILENCE_LIMIT}`. Do not add idle timeouts on any hop: no Caddy `stream_timeout`/`read_timeout`, and no tokio read timeouts on the socket.
5. **The user hears about an outage only through `crates/ui/src/state/connection_health.rs`.**
   - Under 10 s (`SHOW_AFTER`) shows nothing.
   - The Reconnect button appears only for a typed stop.
   - No surface keeps a timer of its own.
6. **The edge Caddyfile is not deployed by the server deploy.** It is a bind-mounted file on the host. Changing `infra/cloud/single-host/Caddyfile` needs a hand rollout, and `caddy reload` itself drops every websocket (see cause 4).
7. **API logs are lost on every deploy.** `compose --force-recreate` deletes the container and its json log. Copy `docker logs zuse-<env>-api-1` *before* you deploy if you need the last hours (`scripts/trace.py` reads the same log, so it has the same limit). Still open: the fix (P3 below) is on branch `swarajbachu/server-logs-survive-deploys` and waits for a staging trial.
8. **Verify in the real app.** Follow `AGENTS.md` "Verification means real usage". This class has been "fixed" five times on unit tests and API scripts.
   - Flow 5 (a server deploy causes no visible reconnect) is the gate for any change here.
   - Also run a team chat (a team computer) and a personal chat.
9. **The signed-in account is app-wide** (`crates/ui/src/state/cloud_account.rs`). Only this computer's engine's `CLOUD_ACCOUNT_STATUS` watch writes it, and every `AppState` reads it: other computers, cloud computers, cloud conversations, side chats. Never give a state its own copy, and never clear it on an engine attach, reconnect or replacement. Only a different status from the engine (another user or organization, a real sign-out) changes it. One exception: a workspace switch made here names its target first (`AppState::follow_workspace`) and goes back if the engine refuses it.

## The chain

```
desktop UI ──(local RPC)── controller (engine/src/cloud/environment.rs, one socket per account+org+computer)
   └─ wss ── edge Caddy 2.11 (infra/cloud/single-host/Caddyfile) ── API gateway (crates/cloud/src/gateway.rs)
                                                                      └─ wss ── runtime (cloud-runtime/src/supervisor.rs → rpc/src/cloud.rs serve_guest_connected)
```

### Keepalive and timeouts per hop

| Hop | Keepalive | Idle limit | Notes |
|---|---|---|---|
| Controller → gateway | Ping after 15 s quiet (`PING_AFTER` = `PING_EVERY`), 5 s tick | Reconnect after 45 s silent (`SILENCE_LIMIT`), or at once after a 20 s tick gap (sleep) | `crates/rpc/src/cloud.rs` `Liveness` |
| Gateway → any peer | Ping every 15 s (`PING_EVERY`) | Drop after 45 s silent (`keepalive()` → `heartbeat_timeout`) | `crates/cloud/src/gateway.rs` |
| Runtime → gateway | Same `Liveness` as the controller | Same | |
| Caddy | None needed: it relays pings | No `stream_timeout`. Caddy's server `idle_timeout` (5 min) applies only to idle keep-alive HTTP, not upgraded sockets. `lb_try_duration 30s` holds new requests through a restart | Reload closes every socket with 1001 (cause 4) |
| axum/hyper | None | None | |
| Account-events socket (separate) | Server never pings; client only answers | None | Not part of the gateway; reconnects 250 ms → 30 s |

**Result: no hop has an idle timeout that kills an idle websocket.** An idle chat socket carries a ping every 15 s in each direction. The "socket closes every ~17 s on an idle chat" pattern is not an idle timeout. It is cause 1 below.

### Close paths (server side)

All are in `crates/cloud/src/gateway.rs`. Each server close is logged once as `Gateway closed socket code= reason= role=`. Each peer close is logged as `Gateway socket closed reason=peer_closed|read_error_or_eof|heartbeat_timeout`.

| Code | Reason | Trigger |
|---|---|---|
| 1012 | service restarting | `Hub::shutdown` on SIGTERM (deploy). Lease released (`release_gateway`) |
| 4100 | workspace runtime unavailable | A client pending more than 30 s with no runtime attached (`expire`). A legacy client when the runtime reattaches. Activity record failed |
| 4101 | workspace generation changed | Lease renewal fenced (archive, delete, takeover), or the supervisor loop ended |
| 4102 | workspace authorization expired | Per-peer revalidation failed, or batch revalidation took more than 3 s |
| 4103 | workspace paused | Lease renewal found `desired_state='paused'` (idle sleep) |
| 4104 | workspace gateway backpressure | A queue stayed full for 10 s (`FORWARD_WAIT`), or more than 65 peers |
| 4001 | runtime replaced | A second runtime socket attached |
| none | — | Write timeout (10 s data, 2 s control), a bad frame, or a heartbeat timeout |

Upgrade refusals happen before a socket exists (HTTP): `owned_elsewhere` 503, `fenced` 401, `reconnecting` 409, `capacity` 503.

## Why connections drop (real data)

### Data available

- **API logs.** Retention is only since the last deploy: prod 02:43:20Z to 03:47Z and staging 02:31:59Z to 03:47Z on 2026-12-17. Everything before is gone (checklist item 7).
- **Edge Caddy log.** 2026-11-05 to 2026-12-17, 3,610 lines. It logs proxy errors only (502s, aborted responses), not websocket closes.
- **PR bodies.** Incident numbers quoted in PRs #1009 and #1032.

### Every gateway close in the retained window

| Env | Role | Reason / code | Count | Cause | User sees it? |
|---|---|---|---:|---|---|
| prod | client | peer_closed, no code | **131** | **Team-computer replace loop (cause 1)**: every ~16.7 s on 4 team computers | No strip. Team chat tools never connect; shared socket churns |
| prod | runtime | peer_closed, no code | 4 | Runtime's own fast-start hand-over reconnect, 3–5 s after boot (all 4 follow the boot's first uploads and GitHub grant) | No (no chat attached yet) |
| prod | runtime / client | 4103 paused | 2 / 2 | Idle sleep | No (asleep is shown as asleep) |
| prod | runtime / client | 4101 generation changed | 2 / 1 | Computer archived or deleted (`2ed93b…` deleted, `d860c4…` archived) | No |
| staging | runtime | read_error_or_eof, then peer_closed 1.1 s later | 1 + 1 | Boot hand-over right after a DB pool exhaustion burst (02:36:47Z). No close frame | No |
| staging | runtime | peer_closed, no code | 1 | Runtime stop | No |
| staging | runtime | 4101 / 4103 | 1 / 1 | Archive / sleep | No |

Prod total: 142 closes in 64 minutes. **92% (131) were the team-computer loop**, and it was still running when this was written (`workspace_2b0ef9…`, 37 closes and counting). The window starts just after a deploy. The old process's 1012 closes were logged in the container that the deploy deleted, so they cannot be counted. The new process logged no `owned_elsewhere` refusal, and the edge logged no 502. None came from an idle timeout, a credential renewal (`2ed93b…` renewed 3 times with no close) or backpressure.

### Causes ranked

| # | Cause | Evidence and count | Visible? | Status |
|---|---|---|---|---|
| 1 | **Team computers: the controller replaced a healthy shared socket every ~16.7 s.** A team computer's runtime ignores `client.open` (`rpc/src/cloud.rs`, `owner.starts_with("organization:")`, by design since #717: team chats run through the server). So a chat link's identity check (`ENGINE_INFO`, 10 s) never answers. The link fails, asks the controller to retry, the controller's health probe (`ENGINE_INFO`, 5 s) never answers, and the controller replaces the socket. 10 + 5 + ~1.7 s to redial = 16.7 s. Repeats while the chat is open | 131 of 142 prod closes in 1 h. Intervals 16.64–16.84 s. All 5 affected workspaces are `organization:` owned (read-only DB check) | No strip (each outage ~1.7 s, below `SHOW_AFTER`). Visible effects: team chat tools never connect; every request on the shared socket dies every 17 s; a ticket + lease + DB round trip every 17 s per open team chat | **Fixed in this PR** (controller never replaces a team computer's ready socket on retry). The tools gap is P1 |
| 2 | **Deploy restarts.** Before #1032 the old API ran out its 10 s stop and kept renewing 25 s leases. Caddy answered 502 for the gap, then the new process refused with `owned_elsewhere` | Caddy: 50 prod 502 windows 2026-11-05 → 12-17 (one per prod deploy), median 6 s, p90 9 s, max 10 s; 29 of 50 lasted ≥5 s. Staging 78 windows, 4 of them ~2 min. #1032 measured ~32 s total per staging deploy including the lease refusals | Yes, every deploy, until #1032 + Caddy `lb_try_duration` (prod edge 2026-12-17 00:23Z) | Fixed. Since then: 0 502s in the Caddy log and 0 refusals across 2 deploys (staging 02:31Z, prod 02:43Z). **Not yet verified in the real app** (flow 5) |
| 3 | **Computer sleep, archive, delete** (4103, 4101) | 6 closes in the window | No: by design | Correct behaviour |
| 4 | **Edge Caddy reload.** Caddy (2.11.7, no `stream_close_delay`) closes every proxied websocket with **1001 Going Away** when its config is reloaded | The runtime `peer_closed 1001` at prod 2026-12-17 00:23:29Z with a reconnect 1.2 s later is exactly the `caddy reload` of the #1032 rollout (Caddy admin log: `received request` / `load complete` 00:23:29). 1 reload in 4 weeks | Briefly: every socket on both envs at once; recovered within ~1 s, below `SHOW_AFTER` | Documented. Rule: a Caddy reload is a deploy (P4) |
| 5 | **Runtime fast-start hand-over / own stop** (peer_closed or read_error_or_eof, no code) | 4 prod + 3 staging; at boot (~5 s after first transcript upload) or before sleep | No (no chat attached yet) | Expected. The swap path sends no close frame (P2) |
| 6 | **Runtime in-place update swap.** The supervisor future is dropped and the socket aborted with no close frame (`apps/cloud-runtime/src/active.rs` SwapNow). Clients go pending. If the new binary takes more than 30 s, clients get **4100**, and the strip says "The computer is reconnecting" after 10 s | Not in the retained window (no swap happened). Owner-reported 4100 ~30 s after an in-place update. Code path confirmed | Yes, if the chat is open during a swap longer than 10 s | Open: P2 |
| 7 | **Client network / app sleep** (`heartbeat_timeout`, tick gap) | 0 heartbeat timeouts in the window. Caddy logged 130 aborted HTTP responses in 6 weeks (`write: i/o timeout`/`broken pipe` to mobile clients on `/v1/cloud/workspaces` lists): network, not gateway | Only after 10 s | Handled by `Liveness` + wake kicks |
| — | Proxy idle timeouts | None configured on any hop (table above) | — | Guarded by tests |
| — | Credential renewal | Renewals happen without a close since #418 / #415 (3 renewals, 0 closes in window) | — | Fixed |
| — | Lease conflicts (`owned_elsewhere`) | 0 in window; were ~20 s per deploy before #1032 | — | Fixed by #1032 |
| — | Backpressure 4104 | 0 in window; was the "flapping desktop" of #779 | — | Fixed by #779 |

A related storm that is not a gateway close was also seen. During the staging restart 2026-12-16 20:59:44Z, one computer sent **830 requests in 11 s (74/s)** to `runtime/interns/{id}/files`. Every one got a 502 and none waited. Fix proposed as P5.

## Timeline of every attempt

Status: **W** worked · **P** partial (the class came back another way) · **R** regressed (the change caused a new bug) · **U** unproven.

| Date | PR | What it addressed → claimed cause | What changed | Status and what happened next |
|---|---|---|---|---|
| 11-09 | #65 | CI `owned_elsewhere`. A lease leaked when an upgrade disconnected mid-setup | Lease setup finishes in an owned task | W for the leak. Lease contention came back at deploys (#1032) |
| 11-12 | #127/#130/#131/#133 | (feature) runtime self-update swap in place | Stop gateway, park, install, `exec` | Every swap drops the runtime socket without a close frame. Source of cause 6 |
| 11-17 | #208 | Lease renewal load | Renew every 5 s, trust 20 s, **25 s DB lease** | **R (latent)**: the 25 s lease became the ~20 s of `owned_elsewhere` per deploy found in #1032 |
| 11-17 | #210 | Idle runtimes long-polled leases | Gateway pushes command hints; lease errors back off 1→10 s | W |
| 11-24 | #349 | Frozen transcript after sleep or network change: half-open socket never noticed | `Liveness`: ping after 15 s, close after 45 s | W. The constants are now shared (this PR) |
| 11-24 | #342 | Model retries as red errors | Quiet "Reconnecting to the model… 2/5" | W (model layer) |
| 11-25 | #354 | Runtime retried 5xx forever at ≤5 s, silently | WARN at 2 min, 60 s backoff after 5 min | W |
| 11-28 | #415 | Turn lost on credential renewal (401 treated as fatal) | Recover the turn | W |
| 11-28 | #418 | "Computer tools could not connect" forever, no button. The engine loop **stopped after 8 failures** | Desktop backoff 1→30 s, strip after 20 s, working Reconnect. Engine keeps trying every 30 s but still reports `blocked` | **P**: added a second retry loop on the desktop. "Blocked parks the loop" came back in #754 and #991 |
| 11-28 | #450, 11-30 #477 | iOS stuck on Connecting. Gateway 403. Socket closed at ticket expiry every 60 s | Deadlines, no Origin, sockets outlive the ticket | P → #629 |
| 12-02 | #517 | DNS not ready at boot; Retry did nothing | Bounded network retries | W |
| 12-05 | #581 | Steps "running" for 17 h after sleep. RPC reconnect loop had no wake trigger and no attempt bound | Wake/network kicks, 150 s attempt cap, watch resubscribe 2→15 s | **P**: a third loop. Sleep recovery broke again via the token path (#754) |
| 12-06 | #607 | "Resuming computer" forever after wake | History re-read 5/20/60 s; archived tabs stop | W |
| 12-06 | #621 | Dead DB LISTEN: resume p50 0.5 → 15.8 s | 30 s heartbeat, reopen with backoff | W |
| 12-07 | #629 | iPhone: **five timers** deciding reconnects independently | `ConnectionOwner`: one owner | W on iOS. Desktop copied the idea 9 days later (#991) |
| 12-08 | #652 | Fresh runtime fenced, re-inspected every 2 s forever | Lifecycle accepts a prepared binding | W |
| 12-09 | #702 | Cloud chats routed through another desktop's engine; any feed error revoked chats | Own controller; only definite changes revoke | **P**: revoke-on-drop came back in #806 and #823 |
| 12-09 | #720 | (perf) deflate on gateway sockets | Streaming deflate | **R**: split frames caused a reconnect every few seconds (#820) |
| 12-10 | #754 | "Sign in to connect…" every 8 s for hours after wake: **any** token error became `blocked`, and only Reconnect un-parked it | Only signed-out blocks; wake resets backoff; one banner | **P**: the same park through other errors (ticket, record, mid-update, account change), found again in #991 |
| 12-11 | #779 | Flapping desktop: full queue → 4104 close; pump gave up after 2 s | Wait up to 10 s; close codes logged both ends | W |
| 12-11 | #797 | Offline computer "Connecting…" forever | 20 s deadline, then Retry | W |
| 12-11 | #806 | Sidebar dropped cloud chats every ~4.5 min (shared events socket reopened on token refresh → `cacheRevoked`) | One feed per scope; no restart on refresh | W (recurrence of #702) |
| 12-11 | #810 | A normal pause closed with 4101 | Pause closes 4103 | W |
| 12-12 | #820 | Chats with images reconnected every few seconds | Complete each deflate frame | W (fixes #720) |
| 12-12 | #823 | Sleeping computer polled every few seconds; sidebar dropped chats while reconnecting | Ended → stop; reconnecting → wait for lease; scope fencing | W |
| 12-14 | #871 | Updates gated wake admission for 45 s | Background update, idle fence around the swap | P: swaps still drop the socket (cause 6) |
| 12-15 | #953 | First credit turn failed while the socket reattached | Wait up to 20 s for a socket | W |
| 12-16 | **#991** | "Can't reach the computer" + Reconnect while the computer was fine. **Three stacked loops**; any untyped `blocked` parked | Controller `run` is the only loop: backoff to 10 s, then every 15 s, forever. Typed `StopReason`. Desktop backoff deleted. Strip after a **5 s grace** | **R twice**: flicker loop (#1009), UI crash (#1015). Its 5 s grace fired on every deploy (#1032). Shipped in preview.10 (#1003 note "Cloud chats reconnect on their own instead of asking you to Reconnect") |
| 12-16 | #1007 | API-only tests missed desktop bugs | Desktop release gate; flow 3 restarts the staging API | W: caught #1009 |
| 12-16 | **#1009** | Regression from #991: every link's retry **replaced** the shared socket. "restored"/"lost" every ~180 ms, **296 times in 60 s**, strip stuck 5 min | Retry on a ready socket probes `ENGINE_INFO` (5 s) and replaces only if the probe fails and `failedEpoch` matches. Link pacing 250 ms→4 s | W for personal computers. **R for team computers**: the probe can never succeed there, so every link failure replaced the socket every ~16.7 s (cause 1, live in prod until this PR) |
| 12-16 | **#1015** | App SIGABRT after a reconnect or Try again: `Source::retry` used bare `tokio::spawn` on the GPUI thread (introduced by #991) | Spawn on the handle captured at open | W. Test `a_retry_from_a_thread_without_a_runtime_reaches_the_controller` |
| 12-16 | #1019, 12-17 #1026 | Agent tests killed the runtime cgroup → "runtime unavailable" until the backstop | Sweep only own service; agent scopes; relaunch after signal kill | U: real systemd not verified |
| 12-17 | **#1032** | Strip on **every** deploy, sometimes >30 s. Old API ran out its 10 s stop; Caddy 502 for ~13 s; old process kept renewing 25 s leases → ~20 s `owned_elsewhere` | SIGTERM: close all with **1012**, release leases, 3 s drain. Caddy `lb_try_duration 30s`. One `ConnectionHealth` (10 s show, 2 s settle, re-drops merged), `fault: cloud\|computer`, Reconnect only after a typed stop. Fast retries capped at 4 s ×16, then 15 s | Server and edge live since 2026-12-17 00:20–00:23Z. Logs show 0 502s and 0 refusals across 2 deploys since. **U in the real app**: flow 5 not yet driven with screenshots. A runtime restart over 10 s still shows "The computer is reconnecting" (cause 6) |
| 12-17 | #1033 | Unknown event kind → reconnect loop; unknown control dropped the connection | Tolerant decoders, `Control::Unknown` | U: needs app and runtime releases in the field |
| 12-17 | `swarajbachu/fix-empty-intern-after-reconnect` | New cloud Intern's chat empty, model picker loading forever (prod, 0.28.0): the gateway's availability notice ended the controller's channel during the desktop's **first** identity check, and the first connection tried once ("connection closed", never retried; parking, item 3 below) | First connection follows the controller like a reconnect (`first_connection`); a failed start of a cloud computer is offline with Retry and retried with backoff | U until a new cloud Intern is created in the real app |
| 12-18 | `swarajbachu/one-app-wide-cloud-account` | Fake sign-out, desktop 0.28.1 (prod, owner): the composer refused a Cloud send with "Sign in to your Zuse account to start a cloud thread" while Settings showed the account, at 12:36Z and at 14:05:14Z (46 s after the 14:04:28Z API deploy). Each `AppState` kept its own copy of the account. An engine attach or engine change blanked it until that state's watch delivered again. Cloud conversations (`single_chat_only`) never started the watch, and another computer's state dropped every frame (its engine is not the watch's) or had none while this computer's engine was away | One app-wide account fed only by this computer's account watch; every state reads it; attach, reconnect and replacement never blank it; sign-out and user/org switches reach every state (scope side effects and redraws). The account watch keeps its frames across reconnects of the same engine | U until flows 1 and 5 are driven in the real app |
| 12-17 | this PR | Cause 1 (team loop); keepalive constants duplicated and untested; no guard on the edge config or the stop budget | See "Fixes in this PR" | U until a team chat is driven on staging |
| 12-18 | `swarajbachu/sends-survive-runtime-restart` | Prod (desktop 0.28.1, cloud Intern `workspace_deec48e6…`): "Couldn't send — Send failed: The cloud action was not confirmed" when the computer's runtime restarted for an in-place update (runtime socket closed 14:15:32.656Z, the desktop's client socket 14:15:32.902Z, gateway `workspace_gateway_reconnecting` 409s at 33.590 and 36.831). No task command row; no task-commands refusal logged. Causes: (1) a cloud computer's chat sent `QueueCommand`/`QueueMessage` over its relayed link (`state/cloud_connection.rs`), which ends with every gateway epoch although the server admits these without the computer; (2) each relayed frame got a fresh `logicalCommandId`, so no attempt could be repeated safely; (3) `maybe_forward` turned "server not reached / 5xx" into a final `Failed("The cloud action was not confirmed…")`; (4) the composer's host-chat send path never retried | Commands go straight to the controller (`CloudTarget::command`), never over the relayed link; one `cloudCommandId` per message; `crate::cloud_delivery` repeats the same request while not admitted or unanswered (0.5 s → 5 s, 20 s per attempt, 60 s deadline), shows a reasoned refusal at once and "not confirmed" only after the deadline. The engine reports not-reached and 5xx/408/429 as `cloud_task_unreachable` (`task_command_not_admitted`). Server admission is idempotent by command id, so a lost reply is resolved by the same id, never a second message | U until a message is sent during a runtime swap and a staging deploy in the real app |
| 12-21 | `swarajbachu/team-computers-answer-the-app` (#1182) | Prod, desktop 0.29.0, team workspace (`workspace_d9ba75b9…`): a team's new cloud Intern posted its first message and question card ("Where should I start?"), then nothing sent from the desktop landed. The answer and follow-ups stayed faded, "Writing a reply" never ended, the model picker stayed on "Checking available agents…". Desktop: `engine bootstrap failed transport: Computer identity timed out ms=12626 remote=true target=Cloud`, repeating; gateway: client `peer_closed` on a backoff; runtime healthy and idle. Cause: the runtime still ignored every `client.open` on a team computer (#717, the root of cause 1), and since the computers relay model the cloud Intern view runs on the remote engine, so its identity check could never succeed. #1037 had stopped the socket churn but left the dead link (P1) | The runtime serves a direct client the server granted edit (`zuse_rpc::cloud::admits_direct_client`): a personal computer's owner, or any well-formed member of a team computer; viewers, empty actors and the organization itself are refused per connection with `cloud_direct_access_refused` (fails at once, socket stays up). On a team computer the gateway-served engine is wrapped in `CanonicalTaskRpc`, so a member's work still goes through server admission. The controller's team special case became a per-connection proof (`answered_on`): a team socket is replaced on a failed probe only after it has answered on that connection. Version mix: desktop 0.29.0 + new runtime works (its controller never probes team sockets, its link is now answered); new desktop + old runtime behaves as before (probe, never answered, socket kept) until the runtime updates in place | U until a team Intern is driven on staging and prod in the real app |
| 12-21 | `swarajbachu/cloud-computer-survives-account-blips` | Prod, desktop 0.29.0, team workspace: a cloud Intern was replying, then the composer showed "Couldn't connect: Cloud access ended. Return to the controller and select this workspace again." with Retry, followed by "Chat choices unavailable" with Refresh access; the model picker could not change models and neither button recovered it until restart. Nobody switched account or workspace; the gateway logged only a normal client `peer_closed` at 10:01:22Z (no fence, no error). Cause: `Source::open`'s watch (`state/cloud_connection.rs`) ended the connection for good on (a) any account status that was not exactly the owner in the team (no user yet, a missing `orgId`, the stream ending) or (b) the computer's status watch ending. On the desktop the native runtime host cuts every relayed stream, `CLOUD_ENVIRONMENT` included, with `take_until(foreground.generation)`, and `reconcile_actor` rotates that generation whenever the actor, the selection tuple (org plus membership) or the profile's session lifetime changes, so (b) is the likelier path; the gateway close is the controller dropping the computer's socket once its last watcher went away. Retry was a dead end for a cloud conversation: `retry_connection` returns false on a stopped link and `retry_computer` returned early with no `boot_attempt.remote` | Only a real, well-formed change ends the connection (`cloud_account::Check::ends_connection`: another user, or the owner in another named organization; one classifier shared with the cloud conversation's access check). Both watches reopen on their own with backoff (250 ms to 15 s) and the last computer status stays meanwhile. An open waits up to 10 s for a settled status. A controller client gone for good ends with "The app's cloud connection restarted. Retry to reconnect." Retry and Refresh access on a stopped cloud conversation ask its conversation to reopen the link (`cloud_retry_requests`); Refresh access also reopens a stopped computer | U until a team Intern chat is driven on prod/staging through a token refresh and a workspace profile change |
| 12-22 | `swarajbachu/fix-cloud-upload-after-workspace-switch` (ZUSE-309) | Prod, desktop 0.29.3: after switching workspace, every call to an open cloud computer was refused with "Workspace changed. Reopen this workspace before continuing." until the app restarted. The computer kept the engine client of the workspace that was open when it was first opened; the engine refuses that client's binding for good. Separately, no image could be sent in a cloud Intern's chat: the sent bubble's thumbnail read was refused, and any refused call dropped every file staged for that computer, so the commit always answered "Attachment staging expired". The composer said "the device may be offline" for all of it | One `state::Controller` per app state, swapped where the engine is installed; watches reopen on the swap. Staging is dropped only when the account or organization changed. One uploader (`crates/ui/src/uploads.rs`) restages lost files and gives a typed reason. See [the foundation doc](../foundation/one-workspace-binding-and-uploads.md) | U until driven in the real app |
| 12-22 | `swarajbachu/instant-workspace-switch` | Every workspace switch blanked the sidebar and showed "Loading Interns…", sometimes with "Workspace changed. Reopen…", "Workspace is reconnecting" or "Your account changed". Causes: the `SELECT_ORG` reply and the account status each replaced the foreground; replacing it cleared every list and cloud Interns had no local copy; calls stamped with, or expecting, the workspace before failed loudly; a cloud computer's watch for that workspace kept retrying | One switch path that paints a saved snapshot in the same update, then attaches once; calls made meanwhile wait for the engine; the computer's watch rests while another workspace is open | U until a switch is driven in the desktop app |
| 12-25 | `swarajbachu/reliable-messages-0.30.0` | Interns still loaded on every workspace switch (owner, prod, 0.29.5-preview.1). A switch from one team to another ended the connection of every open Intern as if the account had changed (`ends_connection` took another named organization for one), and opening an Intern in the second workspace dropped the state, chat included, of those in the first. An Intern clicked before the engine had agreed to the switch had no controller, so its chat opened on this computer, where it does not exist. | Another workspace rests the connection; only another user ends it. Computers of the person's other workspaces keep their state. What is opened during a switch waits for the engine. A list for another workspace takes no Intern away. | U: found by reading and covered by tests (I16, I20); not driven in the real app |

## What retries did wrong, over time

1. **Storms.**
   - The #1009 flicker: 296 replace cycles per minute, because every link could replace the shared socket.
   - The #820 split-frame reconnect every few seconds.
   - #581's transcript watch failing every 2 s for 17 h.
   - #754's "Sign in…" every 8 s for hours.
   - #823's sleeping computer polled every few seconds.
   - Today's team loop: one replace every 16.7 s per open team chat.
   - The runtime's 74 req/s to Intern files during a restart.
   - Common thread: a retry with no proof that the thing it replaces is broken, or with no backoff on 5xx.
2. **Crashes.** #1015: `tokio::spawn` from a sync method called on the UI thread killed the app (`panic = abort`). Any sync entry point (a click) must spawn on a captured `Handle`.
3. **Parking (never retrying).**
   - The engine stopped after 8 failures (#418).
   - Any token error meant `blocked` with no timer (#754).
   - Any untyped `blocked` parked (#991).
   - One-shot `connect_execution` (#418).
   - One-shot first connection of a link (0.28.0): only reconnects followed the controller, so a new computer becoming available during the first identity check left a cloud Intern's chat empty for good.
   - Each fix covered only the causes seen that day. Since #991 only a typed `StopReason` stops retrying; everything else retries forever (`transient_failures_slow_down_but_never_stop_retrying`).
4. **Banner timing.**
   - 20 s (#418): too slow to explain a real outage.
   - 5 s `GRACE` (#991): fired on every deploy.
   - 10 s show / 2 s settle / re-drops merged (#1032).
   - Two banners at once (#754: tray row plus strip).
   - The strip blamed "the computer" when the app had lost Zuse cloud (#1032 adds `fault`).
5. **Button semantics.**
   - First no button at all (#418).
   - Then Reconnect was the *only* thing that un-parked the controller (#754, #991), so users had to press it.
   - Then Reconnect replaced the shared socket (#991 → #1009).
   - Now Reconnect appears only after a typed stop and asks the controller to retry, which keeps a socket that answers.
6. **Lease contention.**
   - A leaked lease on an interrupted upgrade (#65).
   - The 25 s lease (#208) plus an old process still renewing during its graceful stop gave ~20 s of `owned_elsewhere` per deploy (#1032).
7. **Missing resume.**
   - Half-open sockets were never detected (#349).
   - Watches never resubscribed (#581).
   - State followed only an attached connection (#607).
   - iOS closed at ticket expiry (#477).
   - Resume is content-hash based (`TranscriptResume`), not sequence replay. In-flight RPCs fail with "may have completed" and are not replayed (`rpc/src/reconnect.rs`).
8. **Several retry state machines.**
   - Before #991 the desktop had the engine loop, the RPC reconnect loop, the chat backoff with notice timers, the watch backoff and the sidebar retries.
   - iOS had five timers (#629).
   - Now the controller is the only dialer. Links only pace their requests to it (250 ms→4 s) and never dial.
9. **Per-state copies of app-wide facts.** The signed-in account lived in every `AppState`, each with its own watch and its own clearing on attach. A reattach after a deploy, or a state that never ran the watch (cloud conversations, other computers), reported "signed out" and refused to send (2026-12-18). Read app-wide facts from one source (rule 1 in the README).
10. **Health checks that can't succeed.** #1009's probe assumed every runtime answers `ENGINE_INFO`. Team computers did not until #1182, so the probe turned every link failure into a replace (cause 1). A probe must be something the far end is *guaranteed* to answer, or it must not decide a replacement. Since #1182 a team connection's probe decides only after that connection has answered once.

## What is true now, and why

- **A deploy is quiet at the server.**
  - Gateway peers get 1012 and the lease is released before exit (#1032).
  - Caddy holds new requests and upgrades for up to 30 s while the new process starts (#1032 edge).
  - Evidence: no 502 since the edge change; no refusal after the 02:43Z prod deploy.
  - Not verified in the real app.
- **Idle sockets stay up.** Both ends ping every 15 s and drop after 45 s of silence, from one shared constant. No hop has an idle timeout.
- **One dialer, one retry policy.**
  - The controller retries forever: 0.5→4 s for 16 tries, then 15 s.
  - It stops only on a typed reason.
  - A retry replaces a ready personal-computer socket only if that socket fails a 5 s probe and the failure names the current epoch.
  - It never replaces a team computer's ready socket until that connection has answered a probe; a team runtime answers its edit members since 2026-12-21 (#1182).
- **The user sees nothing for an outage under 10 s.** After that they see a calm strip naming the side that is down. They see a Reconnect button only for a typed stop.
- **Credential renewal, backpressure and compression** no longer drop sockets (#418/#415, #779, #820).

## Invariants: never break these

| # | Invariant | Guarded by |
|---|---|---|
| I1 | A deploy never closes a stream without 1012 and a lease release | `crates/cloud/src/gateway.rs` `shutdown_tests::stopping_closes_peers_as_restarting_and_releases_the_lease` (exists) |
| I2 | The stopping API finishes its hand-over before the container runtime kills it | `apps/cloud/src/main.rs` `deploy_invariant_tests::a_stopping_api_hands_over_before_it_is_killed` (**new**) |
| I3 | The edge holds requests through a restart and never times out a websocket | `apps/cloud/src/main.rs` `deploy_invariant_tests::the_edge_holds_requests_through_a_restart_and_never_times_out_sockets` (**new**). Guards the repo copy only; the live file is hand-synced (checklist 6) |
| I4 | An idle stream is kept alive by ping; only a silent one is dropped | `crates/protocol/src/cloud_gateway.rs` `keepalive_tests::silence_outlasts_several_pings`; `crates/cloud/src/gateway.rs` `keepalive_tests::{an_idle_peer_that_answers_pings_is_never_dropped, a_silent_peer_is_dropped_at_the_limit}`; `crates/rpc/src/cloud.rs` `liveness_tests::{an_idle_socket_that_answers_pings_is_kept, a_silent_socket_is_replaced_at_the_silence_limit, a_tick_after_a_sleep_reconnects_at_once}` (all **new**) |
| I5 | No user-visible state for an outage under 10 s; no flashing on a flapping link | `crates/ui/src/state/connection_health.rs` `a_three_second_outage_shows_nothing`, `a_fifteen_second_outage_shows_the_status`, `a_flapping_connection_does_not_flash_the_notice`; `availability.rs` `a_deploy_restart_is_silent_and_a_long_outage_is_calm` (exist) |
| I6 | A single retry state machine: only the controller dials | `crates/engine/src/cloud/environment.rs` `only_the_controller_dials_a_cloud_computer` (**new**) |
| I7 | A retry never replaces a shared socket that is not proven broken | `a_retry_never_replaces_a_healthy_shared_connection` (exists); `a_retry_never_replaces_a_team_connection_that_never_answered`, `a_team_connection_that_answered_is_replaced_when_it_stops` (#1182); `crates/ui/src/state/cloud_connection/tests.rs` `two_links_share_one_connection_across_a_restart` (exists) |
| I8 | Retries never stop on their own except for a typed reason | `transient_failures_slow_down_but_never_stop_retrying`, `every_transient_failure_retries_on_its_own`, `a_typed_stop_waits_and_an_explicit_retry_tries_at_once` (exist) |
| I9 | Reconnect is offered only when retries have stopped | `connection_health.rs` `no_reconnect_button_while_retries_continue`; `availability.rs` `reconnect_is_the_controllers_retry` (exist) |
| I10 | A retry from the UI thread never crashes | `cloud_connection/tests.rs` `a_retry_from_a_thread_without_a_runtime_reaches_the_controller` (exists) |
| I11 | A lease is never extended by a transient failure; a pause closes as pause | `gateway.rs` `capacity_tests::transient_failure_cannot_extend_ownership_or_mask_fencing`, `a_paused_computer_closes_as_paused_not_as_a_generation_change` (exist) |
| I12 | Backpressure slows a socket instead of closing it; every compressed frame is whole | `backpressure_tests::a_replay_burst_larger_than_the_queue_waits_instead_of_closing_the_client`, `capacity_tests::each_gateway_frame_is_complete_even_for_large_image_like_payloads` (exist) |
| I13 | A link's first connection follows the controller like a reconnect: a connection replaced under its identity check waits for the next one; only a typed stop ends it | `crates/ui/src/state/cloud_connection/tests.rs` `a_first_connection_follows_the_controller_when_its_computer_becomes_available`, `a_first_connection_ends_on_the_controllers_stop` (**new**) |
| I14 | A message to a cloud computer never rides its gateway link: a runtime restart, gateway reconnect or deploy delays it (same command id, bounded 60 s), never fails it or sends it twice; a reasoned refusal shows at once | `crates/ui/src/cloud_delivery.rs` `a_send_during_a_runtime_restart_is_delivered_once_after_it_returns`, `a_refusal_with_a_reason_shows_at_once`, `a_message_still_unconfirmed_after_the_deadline_shows_as_not_sent`, `an_unanswered_attempt_goes_again_under_the_same_id`; `crates/engine/src/cloud/task_commands/tests.rs` `a_command_the_server_never_answered_is_reported_as_not_admitted` (**new**) |

| I14 | Every state reports the one signed-in account; an engine reattach never blanks it; a real sign-out or a user/org switch reaches every state | `crates/ui/src/state/cloud_account.rs` `every_state_reports_the_signed_in_account`, `reattaching_the_engine_keeps_the_account`, `a_real_sign_out_clears_the_account_everywhere`, `switching_user_or_organization_changes_scope_everywhere` (**new**) |
| I15 | A team computer's runtime answers a direct client the server granted edit, refuses a viewer, an empty actor or the organization at once without dropping the computer's socket, and never runs a member's work outside server admission | `crates/rpc/src/cloud.rs` `organization_runtime_answers_an_edit_member_and_refuses_the_rest`, `organization_guest_refuses_a_viewer_without_dropping_the_computer`, `direct_clients_need_edit_and_a_member_or_the_personal_owner`; `crates/cloud-runtime/src/supervisor.rs` `a_team_computer_serves_members_reads_but_admits_their_work_through_the_server` (**new**, #1182) |
| I16 | A cloud computer's connection ends for good only when another user signs in. Another workspace of the same person rests it until the return. A partial, signed-out or organization-less status and an ended account or computer-status watch keep it (the watches reopen with backoff). After it ends, Retry and Refresh access reopen it | `crates/ui/src/state/cloud_connection/tests.rs` `a_transient_account_status_keeps_the_connection`, `another_workspace_rests_the_connection_until_the_return`, `a_real_account_switch_ends_the_connection`, `an_ended_account_watch_is_opened_again`, `an_ended_environment_watch_is_opened_again_and_the_link_stays`, `an_open_waits_for_a_settled_account_status`, `retry_and_refresh_access_reopen_an_ended_connection` (**new**) |
| I17 | What outlives a workspace switch keeps the state's `Controller`, never an engine or its client: an open cloud computer keeps answering after any number of switches | `crates/ui/src/state/cloud_connection/tests.rs` `an_open_computer_keeps_answering_after_workspace_switches`; `crates/ui/src/state/controller.rs` `nothing_new_keeps_an_engine_past_a_workspace_switch` (**new**) |
| I18 | A refused call never discards files in flight, and a file whose staging is gone is staged again from the draft | `crates/engine/src/cloud/task_commands/tests.rs` `a_refused_call_leaves_an_upload_in_flight_alone`; `crates/ui/src/uploads.rs` `a_file_lost_by_a_restarted_device_is_uploaded_again_whole`; `launch_upload.rs` `a_file_whose_staging_expired_is_uploaded_again` (**new**) |
| I19 | A failed upload shows its own reason; "may be offline" only for a dropped connection; an Intern's files never go through the API server | `crates/ui/src/uploads.rs` `only_a_dropped_connection_says_the_computer_may_be_offline`; `send_upload.rs` `an_interns_image_goes_straight_to_its_computer`, `an_interns_image_that_cannot_go_says_why_and_stays_in_the_draft` (**new**) |
| I20 | A workspace switch is never a reconnect: the first frame is the target's snapshot, the foreground is replaced once, the last pick wins, and late replies for the workspace before show nothing | `crates/ui/src/shell/workspace_switch_tests.rs` (**new**); rules in `../foundation/workspace-switching.md`. Interns: `an_opened_intern_is_there_after_a_switch_and_back`, `an_intern_clicked_during_a_switch_opens_on_its_computer`, `interns_go_only_when_their_own_workspace_says_so` |
| I21 | An unsent draft (text, files, a new chat's picks) survives a quit, a crash and a workspace switch, comes back only in its own chat and workspace, and names a file that is gone instead of dropping it | `crates/ui/src/composer/draft_disk/tests.rs` (**new**); rules in `../foundation/one-workspace-binding-and-uploads.md` |
| I22 | Only `uploads` picks a file's route, and none passes through the API server; a device that lost a queued file's chunks gets them again | `crates/ui/src/composer/cloud/send_upload.rs` tests (storage refuses a chunk without `directOnly`); `crates/engine/src/doc_host.rs` `a_host_that_lost_the_chunks_gets_them_again` (**new**) |
| I23 | On the web, a connection lost while a computer wakes ends that attempt and the chat tries again by itself; it never waits for an answer that cannot come | `apps/web-solid/e2e/hosted-chats.mjs` steps "a dropped connection comes back by itself", "a connection dropped while a computer wakes comes back by itself" (**new**) |
| I24 | The server names its TLS library before anything dials. With two linked and none named, the first `wss://` dial panics, the task following that computer dies with it, and the page waits for good (prod 2026-12-25, web chats; loopback stacks dial `ws://` and never saw it) | `crates/cloud/tests/tls_provider.rs` (**new**) |

**Invariants with no automated test yet:**

- **A runtime update swap shows nothing for its normal duration.** There is no swap harness that runs a real `exec` against a gateway. It needs P2 first.
- **A deploy causes no visible reconnect, end to end.** This needs the desktop gate (`scripts/desktop-release-gate.sh` flow 3) on every server PR, with a real app and screenshots. A unit test cannot cover the edge, the process swap and the app together.
- **Runtime supervisor backoff and 4101 handling** (`cloud-runtime/src/supervisor.rs`) have no unit tests.
- **A Caddy reload is invisible.** It is not today (cause 4). See P4.

## Fixes in this PR

1. **The team-computer replace loop (cause 1).**
   - The controller's `Environment` knows whether its computer's runtime answers direct requests (`direct_requests = organization.is_none()`).
   - On a team computer, a retry of a *ready* socket returns `Healthy` without probing or replacing. Keepalive (45 s silence) still replaces a dead one, and a waiting socket still retries at once.
   - This stops the 16.7 s churn, which was 92% of all prod gateway closes.
   - Ships with the desktop (the controller runs in the app).
2. **One keepalive contract.**
   - `zuse_protocol::cloud_gateway::{PING_EVERY, SILENCE_LIMIT}` replace the gateway's inline 15/45 literals and the client's private copies.
   - The gateway's drop decision is a pure `keepalive()` with tests.
   - Client `Liveness` gained its first tests.
3. **Deploy-path guards.**
   - Tests pin the stop budget against compose's stop timeout.
   - Tests pin the Caddyfile's restart hold and the absence of socket timeouts.

## Proposed fixes not in this PR (bigger)

- **P1: team chat tools.** Done differently in #1182 (2026-12-21): the runtime now answers edit members instead of the desktop skipping the link. Original note: a team computer's runtime ignores direct requests by design (#717), but the desktop still opens a tools link for team chats. It waits 10 s on `ENGINE_INFO` after each history refresh and never connects. Proposed fix:
  - In `crates/ui/src/shell/cloud_conversation/availability.rs` `Machine::connect`, return early when the target has an organization. Pass `target.organization.is_some()` in `Facts`.
  - Show tools as unavailable for team computers until the runtime serves members.
  - Alternatively, have the runtime answer `client.open` from a member with an explicit refusal frame instead of silence, so the link fails at once.
- **P2: runtime swap and restart closes cleanly and quietly.**
  - Before `exec`, the runtime sends `Close(1012, "runtime updating")`. Today `active.rs` SwapNow drops the supervisor and no close frame is sent.
  - On that code the gateway marks the room `updating` and extends clients' `pending_until` from 30 s to 120 s (`gateway.rs` `pending()`/`expire()`), so they never get 4100 mid-swap.
  - The controller reports `fault: computer` with an `updating` hint, and `ConnectionHealth` keeps it silent for 60 s.
  - Test: a gateway room test that a runtime closing with 1012 keeps pending clients past 30 s.
- **P3: keep API logs across deploys.** In `infra/cloud/single-host/compose.yaml` set `logging: driver: journald` with `tag: "{{.Name}}"`; `docker logs` still works, and the host journal already keeps ~670 MB. Or have the deploy scripts run `docker logs <old> > /var/log/zuse/api-<env>-<sha>.log` before `--force-recreate`. Without one of these, no investigation like this one can see more than an hour back.
- **P4: Caddy reload is a deploy.**
  - Either add `stream_close_delay 10m` to each `reverse_proxy` so reloads stop cutting every socket at once (the old config serves existing sockets until they end or the delay passes),
  - or only reload in a quiet window and drive flow 5 afterwards.
  - Prefer the delay, and add it to I3's test.
- **P5: runtime HTTP calls back off on 5xx.** The Intern Drive path (`crates/cloud-runtime/src/interns.rs` `ServerRequests::post` → `Authority::post`) returned 502s to a caller that retried 74 times a second.
  - Give `Authority::post` a shared outage gate: after a 502/503/connect error, hold calls for 250 ms → 5 s, cleared by the next success. This is the same policy as the supervisor's authority backoff.
  - Then find the caller loop in the engine Intern files path (`crates/engine/src/interns/remote_files*`).
- **P6: the desktop release gate on server PRs.** Run `scripts/desktop-release-gate.sh` flow 3 (restart the staging API with a chat open, expect no strip and a reply) on every PR that touches `crates/cloud/src/gateway*`, `apps/cloud`, `crates/rpc/src/cloud.rs`, `crates/engine/src/cloud/environment.rs` or `crates/ui/src/state/{cloud_connection,connection_health,remote_connection}*`. Add the same flow for a team computer.
