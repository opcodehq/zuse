# Reliability ledger

The bug classes that kept coming back in December 2026, written down so we stop
re-creating them. Each class file records what the user saw, every occurrence
with its date and PR, the real root causes, which fixes worked and which did
not, the invariants that keep the class closed, and a checklist to read before
touching that area.

Before changing cloud, Intern, Slack, runtime, update or start code, read this
page and the class file for the area. Keep its invariants and their tests
green. Every new incident gets a row in the class's Occurrences table, or a new
class file when it fits none.

## Index

Status counts come from each file's Invariants table:

- **Tested**: a test or CI check on main enforces it. Partial coverage counts here and is flagged in the file.
- **Added**: a test or check added with this ledger.
- **Missing**: no automated guard yet. The file gives a precise test spec.

| Class | File | Invariants | Tested | Added | Missing |
|---|---|---|---|---|---|
| Cloud Intern is not the local Intern (UI and behaviour drift) | [cloud-intern-parity.md](cloud-intern-parity.md) | 52 | 13 | 35 | 4 (ZAP-16, 17, 19, 49); ZAP-16 to 19 each appear twice (two branches numbered in parallel) |
| Version skew between desktop, server and runtime | [version-skew.md](version-skew.md) | 17 | 10 | 3 | 4 (SKEW-10, 12, 13, 14) |
| Silent machine cost, computers that never sleep | [machine-cost.md](machine-cost.md) | 16 | 10 | 3 | 3 (COST-06, 15, 16) |
| Updates that block work or never apply | [updates.md](updates.md) | 19 | 11 | 7 | 1 (UPD-15) |
| Base and runtime rollouts breaking new computers | [base-runtime-rollouts.md](base-runtime-rollouts.md) | 16 | 6 | 7 | 3 (ROLL-2, 3, 14) |
| Slack delivery | [slack-delivery.md](slack-delivery.md) | 28 rows (SLACK-19 used three times) | 18 | 9 | 1 (SLACK-17); SLACK-25 Intern files; SLACK-26 anyone in the Slack workspace may message a team Intern |
| Slack delivery | [slack-delivery.md](slack-delivery.md) | 20 | 16 | 1 | 3 (SLACK-8, 17, 18) |
| Slack delivery | [slack-delivery.md](slack-delivery.md) | 19 | 14 | 2 | 3 (SLACK-8, 17, 18) |
| Agent work killing the runtime | [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md) | 13 | 10 | 1 | 2 (KILL-11, 12), and KILL-7 unit half |
| Things merged to the wrong base | [wrong-merge-base.md](wrong-merge-base.md) | 7 | 0 | 3 | 4 (BASE-2 manual by design, 4, 5, 6) |
| Startup speed regressions (investigation ongoing) | [startup-speed.md](startup-speed.md) | 9 | 5 | 0 | 4 (START-4, 5, 6, 9) |
| Verification gaps: scripts reported as "verified" | [verification-gaps.md](verification-gaps.md) | 9 | 3 | 2 | 4 (VER-5, 6, 7, 8) |
| Command sender identity: Slack requests refused, stuck computer | [command-sender-identity.md](command-sender-identity.md) | 7 | 5 | 2 | 0 |
| Publications: a published link answers "Not found", who may make one public | [publications.md](publications.md) | 9 | 0 | 8 | 1 (PUB-6) |
| Lost in-flight work: a session restart stops every agent | [lost-in-flight-work.md](lost-in-flight-work.md) | 4 | 0 | 1 | 3 (WORK-1, 3, 4) |
| Silent turn failures: a turn that never starts, one message failing every later turn, or a model that stops responding | [silent-turn-failures.md](silent-turn-failures.md) | 7 | 0 | 6 | 1 (SILENT-7) |
| Model names: the chip switches to a raw id mid-chat | [model-names.md](model-names.md) | 5 | 0 | 4 | 1 (NAME-5) |
| Inference relay: replies dropped for being slow, and charged anyway | [inference-relay.md](inference-relay.md) | 14 | 0 | 13 | 1 (INF-5) |
| Shipped but off on the hosted servers, and nothing says so | [hosted-features-off.md](hosted-features-off.md) | 4 | 0 | 2 | 2 (HOSTED-3, 4) |
| Prod database connections: a restart crash-loops, or held connections stall the pool | [database-connections.md](database-connections.md) | 6 | 1 | 3 | 2 (DB-1, 2) |
| Brief outages told people to set up or reconnect again, or refused a model pick | [transient-failures-as-setup-errors.md](transient-failures-as-setup-errors.md) | 4 | 0 | 4 | 0 |
| Teams locked out of their own workspace by a static allow-list | [team-access.md](team-access.md) | 1 | 0 | 1 | 0 |
| Messages lost, blocked or sent twice on the way to a cloud computer | [message-delivery.md](message-delivery.md) | 18 | 0 | 18 | 0 |
| Messages lost, blocked or sent twice on the way to a cloud computer | [message-delivery.md](message-delivery.md) | 30 | 0 | 30 | 0 |
| Failures that take hours to find: no shared id, no code on screen, logs lost on deploy | [untraceable-failures.md](untraceable-failures.md) | 10 | 0 | 8 | 2 (TRACE-8, 9) |
| Messages lost, blocked or sent twice on the way to a cloud computer | [message-delivery.md](message-delivery.md) | 24 | 0 | 24 | 0 |
| Visible reconnects | [reconnect.md](reconnect.md) | see file | | | |
| **Total (excluding reconnect)** | | **164** | **89** | **38** | **37** |
| **Total (excluding reconnect)** | | **165** | **89** | **38** | **38** |
| **Total (excluding reconnect)** | | **163** | **87** | **39** | **37** |
| **Total (excluding reconnect)** | | **164** | **87** | **39** | **38** |
| **Total (excluding reconnect)** | | **165** | **89** | **39** | **37** |
| **Total (excluding reconnect)** | | **166** | **89** | **39** | **38** |
| **Total (excluding reconnect)** | | **164** | **87** | **40** | **37** |
| **Total (excluding reconnect)** | | **168** | **89** | **40** | **39** |
| **Total (excluding reconnect)** | | **169** | **89** | **40** | **40** |
| **Total (excluding reconnect)** | | **173** | **87** | **49** | **37** |
| **Total (excluding reconnect)** | | **174** | **87** | **50** | **37** |
| **Total (excluding reconnect)** | | **175** | **87** | **51** | **37** |
| **Total (excluding reconnect)** | | **177** | **87** | **53** | **37** |
| **Total (excluding reconnect)** | | **212** | **87** | **88** | **37** |
| **Total (excluding reconnect)** | | **185** | **87** | **61** | **37** |
| **Total (excluding reconnect)** | | **195** | **87** | **73** | **35** |
| **Total (excluding reconnect)** | | **194** | **87** | **70** | **37** |
| **Total (excluding reconnect)** | | **199** | **87** | **75** | **37** |
| **Total (excluding reconnect)** | | **200** | **87** | **75** | **38** |
| **Total (excluding reconnect)** | | **201** | **87** | **76** | **38** |
| **Total (excluding reconnect)** | | **195** | **87** | **71** | **37** |
| **Total (excluding reconnect)** | | **202** | **87** | **77** | **38** |
| **Total (excluding reconnect)** | | **208** | **87** | **83** | **38** |
| **Total (excluding reconnect)** | | **198** | **87** | **74** | **37** |
| **Total (excluding reconnect)** | | **211** | **87** | **86** | **38** |
| **Total (excluding reconnect)** | | **212** | **87** | **88** | **37** |
| **Total (excluding reconnect)** | | **204** | **87** | **78** | **39** |
| **Total (excluding reconnect)** | | **218** | **87** | **94** | **37** |

Open work that will flip rows from Missing to Tested when it merges:

- `swarajbachu/slack-command-delivery` (#1044): Slack chats launch like desktop chats (`server-admitted-v2`, start alongside checkout, request as first turn) and keep their Slack label on task commands (SLACK-8, SLACK-19).

When one of these lands, update the Status column in the same PR.

## Rules distilled from every class

These are the patterns behind most of the occurrences. A change that breaks one
of them needs a written reason in its PR.

1. **One resolver per concept, no per-surface copies.** Which computer a call
   targets, who owns a thread, which model a launch runs on, who sent a command,
   whether a chat is busy: each has exactly one function, and every surface
   calls it. Cloud Intern drift (#1005, #1006, #1029, #1035), the Slack
   nested-actor rejection (#911) and the 15-hour awake computer (busy defined
   in seven places) all came from the same concept being re-derived.
2. **Policy follows the thing, never the transport.** "Is this an Intern chat?"
   decides access, admission and UI chrome. "Is this a cloud chat?" never does.
   A cloud surface is the local surface fed by a relayed data source. Do not
   add cloud-only branches next to local ones.
3. **Protocols are additive and gated by capabilities.** New fields are
   optional, unknown enum variants decode to a fallback, and a new message kind
   goes only to peers that advertise it. Never gate on version comparisons.
   Every cross-process change states what the previously released app and the
   oldest live runtime do with it ([version-skew.md](version-skew.md)).
4. **Every in-progress state has a deadline, and only working counts as busy.**
   Turns, launches, repairs, downloads and lifecycle operations resolve to a
   visible state on their own. Waiting for a person is not work, so it must not
   keep a computer awake or hold an update; an update restart carries a
   waiting question instead of waiting for its answer. Failure never leaves a provider
   machine running.
5. **Updates never sit on the message path.** Downloads happen in the
   background, the swap happens at a safe boundary, and a failed update falls
   back to the current version. A user's message is never slowed by an update.
6. **Certification must exercise first start.** A base or runtime is not
   certified until a brand-new computer has booted from it, enrolled, run a turn,
   updated in place and run another turn. `--version` and a supervisor ping
   prove nothing ([base-runtime-rollouts.md](base-runtime-rollouts.md)).
7. **The runtime is protected from the work it hosts.** Agent processes run in
   their own slice and memory budget, repair only touches services it owns, and
   a killed runtime rejoins on its own.
8. **One production rollout at a time.** Ship one server deploy, base or
   runtime promotion, verify it with the everyday flows in the real app, then
   ship the next. If a flow breaks, roll back first and investigate second.
9. **Real-app verification, not scripts.** API scripts, unit tests and health
   checks are not verification. A release gate that tested nothing must fail,
   not pass. Name exactly which flows were driven in the real app and list
   everything else as not verified ([verification-gaps.md](verification-gaps.md)).
10. **Merges land on main.** Check the base before merging a stacked PR, merge
    stacks as a stack, and never merge while a helper may still push
    ([wrong-merge-base.md](wrong-merge-base.md)).
11. **Commit and push early; keep state in files.** A session restart stops
    every helper, build and waiter at once. Work that is uncommitted, or only
    described in chat, is at risk until it is pushed. Run
    `scripts/unsaved_work.sh` before ending a session and after a restart, and
    wrap every cargo call in the shared build lock
    ([lost-in-flight-work.md](lost-in-flight-work.md)).
12. **Refusal cleans up after itself.** Check admission before creating
    computers or chats. When work is refused after something was created for
    it, release what was created ([command-sender-identity.md](command-sender-identity.md)).
13. **Fix the class, not the symptom.** When a second bug shares a root with the
    first, stop patching. Write one redesign PR (one type, one resolver, old
    paths deleted) with a test that would have caught both.
14. **Renames stop at the boundary.** Renaming a concept changes Rust
    identifiers and user-visible text only. Table and column names, stored
    keys, ids, folders, sealing labels, routes, JSON fields, error codes and
    method names keep their old values; readers may also accept the new name.
    #1146 renamed them and broke every Slack and Discord Intern query
    ([version-skew.md](version-skew.md)).

## Errors are logged where they happen; no catch-all messages

A failure that reaches the user as "The cloud action was not confirmed" and
nowhere else costs hours. Every failure on the cloud path keeps its cause:

- **Log at the failure point.** `tracing::warn!` (or `error!`) where the error
  is still known, with structured fields: workspace, chat or session, method or
  op, command id, HTTP status, server error code, and the error with its chain
  (`%format!("{error:#}")`). Never log tokens, Authorization headers, request
  bodies, query strings, prompt text, file contents or other secrets.
- **The desktop engine logs every cloud HTTP failure once, centrally.**
  `CloudApi::exchange_conditional` logs each non-success answer (method, route,
  status, code) and each transport failure (without the URL) through
  `cloud/failure_log.rs`. Cloud RPCs log their method and full cause in
  `failure_log::rpc_failure`; task commands log every admission attempt and
  the final outcome in `task_commands::maybe_forward`.
- **User-visible text keeps a stable reason.** A friendly sentence ends with
  the reason, e.g. `… (cloud_task_unreachable)` or
  `… (http 503 workspace_gateway_reconnecting)`; the copy button copies the
  whole text. When no sentence fits, show the real error text, never a new
  generic catch-all. `action_failure_message` is tested to keep the reason.
- **The server logs every 5xx on logged routes** (`routes/refusal_log.rs`) at
  warn, 4xx refusals at info, and `ApiError::unavailable_because(code)` logs
  where an internal 503 came from and the kind of its cause (SQLSTATE or sqlx
  kind, never the error text).
- **The runtime logs refusals** (`cloud_server_command_admission_required` with
  method and op, mailbox decode refusals and lease expiries).
- **Rate-limit loops, don't silence them.** A loop that fails every second logs
  the first failure and then once a minute with a repeat count
  (`failure_log::Throttle`), or logs on change.

## Adding an entry

For a new incident in a known class:

1. Add a row to the class file's Occurrences table: date, PR or commit, what
   broke, fix attempt.
2. If the incident got past an existing invariant, say why in "Fixes that
   didn't", and tighten the invariant or its test.
3. If no invariant covers it, add one with the next ID. Name the test that
   enforces it, or mark it MISSING with a spec precise enough to write: where
   the test lives, its setup, the action, the assertion and the bug it catches.
4. Update the counts in the index above.

For a new class, copy the section layout of an existing file:

- Symptom
- Occurrences
- Root causes
- Fixes that worked / fixes that didn't
- Invariants
- Before you touch X, read this
- Related

Then add a row to the index.

Tests follow [internal-docs/testing.md](../testing.md): each one must catch a
bug we have already shipped or a realistic one, through the public surface.
