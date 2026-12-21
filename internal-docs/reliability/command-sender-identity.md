# Command sender identity: Slack requests refused as "access revoked", leaving a stuck computer

Who sent a command was read from the command's actor in several places, each
with its own idea of the actor's shape. When Slack started wrapping its sender
in a nested actor, every reader that looked at the top level found no member.
Team computers then refused every Slack request, and a computer started for the
refused request stayed up with nothing to do.

## Symptom (what the user saw)

- Someone @mentioned Zuse in a team workspace's Slack channel. The thread got
  no answer, or a delivery failure that quoted an internal code such as
  `organization-access-revoked`.
- Slack had already started a new cloud computer for the request. The request
  was refused on its first lease, nothing else ever reached the computer, and
  it stayed awake and billed until the idle backstop fired.
- Slack messages that did get through showed in the app as a plain user bubble
  without the Slack label, because the author lookup could not name a nested
  sender (see [slack-delivery.md](slack-delivery.md), SLACK-8).
- Personal workspaces kept working. They skip the organization re-check, so
  the bug only showed for teams, the customers the Slack pitch targets.

## Occurrences

| Date | PR/commit | What broke | Fix attempt |
|---|---|---|---|
| 2026-12-14 | #911 (`720647c69`) | Slack tasks for team workspaces store the sender as `{"kind":"slack","member":{...}}`. The lease re-check in `crates/cloud/src/runtime/mailbox.rs` (`command_lease`) kept reading `actor.subject`, `membershipId` and `organizationId` at the top level. | None at the time. Tests used personal workspaces or app-sent commands, so nothing failed. |
| 2026-12-14 to 2026-12-17 | `crates/cloud/src/routes.rs` `attach_command_authors`, `crates/cloud/src/runtime/intern_calls.rs` | The same top-level read in the command author lookup and in Intern call status. Slack senders went unnamed. | None until 2026-12-17. |
| 2026-12-21 | found on production (Legion, team Intern "Wiz 2.0"); fix in #1203 | During the Intern's hourly Slack check-in (a turn no person sent), its hand-off to a worker thread got "delivering to that thread is pending (source actor unavailable)". `active_chat_senders` found no active admitted message for the turn, so `orchestration_sender` had no person and refused with `cloud_orchestration_source_actor_unavailable`, logging nothing. It went through later, once a person's message was the active one. | A team Intern acts as its owner whoever, or whatever, started the turn, so `active_chat_senders` answers its owner without reading message senders. Ordinary team chats are unchanged: no message, no person. Every orchestration refusal is now logged (route and resolver). |
| 2026-12-17 | found on production after the preview.11 rollout | Every Slack `messages.send` to a team computer was marked `state=rejected`, `category=organization-access-revoked`, `ever_leased=false`. The computer Slack had created for the request stayed up with no command to run. | #1040 (`swarajbachu/slack-sender-org-access`): one resolver and one admission, described below. Staging deploy `cloud-staging-slkorg-bc63c03d` (2026-12-17 05:17Z). |

The runtime side (`crates/cloud-runtime/src/mailbox/sender.rs`) already
understood the nested shape. Only the server copies were wrong, which is
exactly the per-copy drift this class is about.

## Root causes

1. **The actor shape was re-derived per reader.** At least four server places
   read the sender with `envelope["actor"]["subject"]` and friends. #911
   changed the shape for one producer and updated none of them. No type stood
   between the JSON and the readers, so the compiler could not help.
2. **Two admission checks that could disagree.** Slack accepted the request
   (and created a computer and a chat for it) under one check. The lease applied
   a different check later and refused the request. Work and cost were created
   for a request the system would never run.
3. **Refusal had no cleanup path.** A refused first command left a computer
   whose only reason to exist was gone. Only the idle backstop, an hour later,
   would release it ([machine-cost.md](machine-cost.md)).
4. **Tests covered the shape that already worked.** The lease and departure
   tests built app-sent actors on team computers and Slack actors on personal
   ones. No test sent a Slack actor to a team computer, the combination users hit.

## Fixes that worked / fixes that didn't

Worked (#1040):

- **One type for every actor kind.** `CommandActor` and `command_principal`
  in `crates/protocol/src/cloud_commands.rs` resolve an app member and a Slack
  sender to the same `CommandPrincipal`. Enqueue, the lease re-check,
  `attach_command_authors`, Intern call status and the computer's execution
  identity all use it, and the hand-written reads are deleted.
- **One sender admission, run twice.** `admit_command_sender` runs when Slack
  takes a request, before any computer, chat or message is created, and again
  at lease time. The two checks can no longer disagree. A refused request gets
  a plain reason in its thread and a warning reaction.
- **A cause-independent backstop.** `release_refused_launch_tx` puts a
  computer to sleep at once when its first command (a Slack request) is refused
  and it never took any other command (marker `rustRefusedLaunch`, through the
  same `force_sleep_tx` the idle backstop uses).
- **Readable failures.** Slack failure replies say what to do instead of
  showing codes (`refusal_text`, `delivery_failure`).

Didn't:

- Fixing the shape at the producer alone would have left four readers ready
  to break on the next actor kind, for example a GitHub-issue sender from #894.
- Relying on the idle backstop for the stuck computer. It works, but only
  after an hour of billed, useless uptime per refused request.

## Invariants

| ID | Invariant | Enforced by | Status |
|---|---|---|---|
| SENDER-1 | Every actor kind (app member, Slack sender acting for a member) resolves to the same principal through one function. | `crates/protocol/src/cloud_commands.rs` `tests::every_actor_kind_resolves_to_its_member` | TESTED |
| SENDER-2 | A team member's Slack request to a team computer is delivered; a request from a member who left is refused. | `crates/cloud/src/github/native/departure_tests.rs`, in `departure_closes_gateway_and_rejects_queued_author` (`slack-request` leased, `slack-pending-departure` rejected) | TESTED |
| SENDER-3 | A Slack request the sender may not run is refused before any computer, chat or queued message is created, and the thread says what to do. | `crates/cloud/src/slack/tests.rs` `a_refused_team_slack_request_creates_nothing_and_says_what_to_do`; wording in `slack_failures_read_as_what_to_do_never_as_codes` | TESTED |
| SENDER-4 | A computer whose first and only command, a Slack request, is refused at delivery is released at once, not left to the idle backstop. A computer that already took commands is left alone. | `departure_closes_gateway_and_rejects_queued_author`: `slack-first-refused` leaves the computer `pausing`/`paused` with `rustRefusedLaunch`; the earlier departure step asserts a used computer stays `ready` | TESTED |
| SENDER-5 | Command authors are named for every actor kind, so a Slack message keeps its Slack label. | `crates/cloud/src/routes.rs` `slack_and_app_senders_are_named_by_their_member`; `crates/cloud-runtime/src/mailbox/rejection_tests.rs` `a_slack_request_on_a_team_computer_keeps_its_slack_label` | TESTED |
| SENDER-6 | No server code reads sender fields out of a raw actor JSON value. | `scripts/test_command_sender_reads.py` (CI "Script tests"): fails on `["actor"]["subject"\|"membershipId"\|"organizationId"\|"role"]` in `crates/cloud/src`, except `runtime/project_preparation.rs`, whose `actor` is a preparation request's member, not a command sender | ADDED |
| SENDER-7 | A team Intern's turn acts as its owner even when no person sent it (schedule, automation, check-in, wake), so its first worker-thread hand-off is admitted; an ordinary team chat with no message still acts as no one; refusals are logged | `crates/cloud/src/routes/bridge_tests.rs` `a_team_intern_acts_as_its_owner_whoever_sent_the_message` (no active message: owner, and `orchestration_sender` admits; plain team chat: none) | ADDED |

SENDER-1 to SENDER-5 flipped to TESTED and SENDER-6 added with #1040.

Still open: Slack chats that use a connected agent start in `mailbox-v1`, so
they skip the fast start and the desktop's `/task-commands` calls on them are
refused (`server_command_admission_update_required`). The follow-up
`swarajbachu/slack-command-delivery` moves Slack to `server-admitted-v2` with
the Slack label carried on task commands (capability-gated).

## Before you touch command senders, Slack admission or the mailbox lease, read this

1. Never read `envelope["actor"]` fields by hand. Use `CommandActor::parse` /
   `command_principal`. When you add an actor kind (GitHub, email,
   an automation), add it to that type and to
   `every_actor_kind_resolves_to_its_member`, and nowhere else.
2. Admission is one function (`admit_command_sender`). If you need another
   check, put it there so that intake and lease agree.
3. Anything that creates a computer for a request must have a path that
   releases it when the request is refused. See COST invariants in
   [machine-cost.md](machine-cost.md).
4. Test the combination users hit: a Slack sender on a team computer, not
   only Slack on personal or app senders on team.
5. Drive the real flow on staging with a team workspace. @mention Zuse in a
   channel, get a threaded reply, reply in the thread and get an answer. Then
   check in the app that the message carries the Slack label and that no
   computer stays awake after a refused request.

## Related

- [slack-delivery.md](slack-delivery.md): the wider Slack class; SLACK-4, SLACK-5 and SLACK-8 track the same bug from the Slack side.
- [machine-cost.md](machine-cost.md): the stuck computer is a machine-cost occurrence.
- [cloud-intern-parity.md](cloud-intern-parity.md): the same "one resolver per concept" lesson.
- [verification-gaps.md](verification-gaps.md): found on production after a script-verified rollout.
