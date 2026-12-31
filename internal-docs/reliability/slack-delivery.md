# Slack delivery

A Slack @mention or thread reply must reach the right cloud chat or Intern, run as the right member, come back in the same thread, and carry its Slack label; every hop in that chain has broken at least once.

## Symptom (what the user saw)

- Connect Slack in Settings opened the browser page, and the next click answered
  `{"error":"slack_oauth_origin_mismatch"}`. After that was fixed, the same
  click was blocked by the browser before it reached Slack.
- The browser said "One more step · Confirm in Zuse", but the Slack panel in
  the app still showed only Connect Slack until the member pressed refresh.
- The Slack panel offered no repository at all ("Prepare or rebuild a cloud
  repository with Slack support"), so Connect stayed disabled, and the agent
  list showed only one agent.
- After reactions shipped, existing installs silently lacked the new scope.
  The only way out was Disconnect, Connect, Confirm. Reinstalling from Slack's
  own app page showed a raw JSON error.
- Replying in a task's Slack thread without @-mentioning Zuse did nothing.
  Agent questions were never posted, so the thread spun until a 24-hour
  timeout. Intern mentions were delivered twice. Credit tasks ran but Slack
  got an error post and never the result.
- In a team workspace, every Slack mention failed with "The task could not be
  delivered (rejected). Open Zuse to inspect it before retrying." Messages
  typed in the desktop app into the same team computers worked.
- A Slack-started chat showed the owner's Slack message as a plain user
  bubble, without the "<author> in #channel · Slack" label.
- A teammate in the Slack workspace mentioned a team Intern and was told to
  connect their Slack account from Zuse settings before it would listen.

## Occurrences

Dates are merge times (UTC) from `gh pr view`. "Found" rows are incidents that
had no merged fix when this file was written (2026-12-17).

| Date | PR/commit | What broke | Fix attempt |
| --- | --- | --- | --- |
| 2026-11-19 | #247 | Slack card shown in Cloud settings while Slack was not enabled on the server | Hid the card until enabled. #911 later unhid the panel |
| 2026-12-14 | #911 (720647c69) | Team workspace Slack tasks introduced the nested Slack actor `{"kind":"slack","member":{...}}`. The runtime side (`cloud-runtime/src/mailbox/sender.rs`) was updated; the server's lease-time org re-check in `crates/cloud/src/runtime/mailbox.rs` (`command_lease`, ~line 271) and the author lookup in `crates/cloud/src/routes.rs` (`attach_command_authors`, ~2558/2570) still read `actor["subject"]` at the top level | Not caught: Slack PG tests stop at the `enqueue` phase, and the lease-revocation test (`departure_tests.rs`) only enqueues app-sent commands |
| 2026-12-14 | #917 | New path: Slack channel to cloud Intern through server-admitted task commands. The task-command input (`zuse_protocol::cloud_task_commands::Input`) has no message source, so the author and channel go only into the prompt text | Shipped as designed; the label gap surfaced later (see 2026-12-17) |
| 2026-12-16 | #994 | Owner could not connect Slack: repository list was always empty because every Slack path kept only projects with `state == "ready"` while managed-base projects stay `connected`; agent list used the static legacy catalog | One shared predicate `zuse_protocol::slack::project_ready`; agents from the member's Launch offers. Staging had no Slack app (`ZUSE_SLACK_ENABLED` unset), so the real OAuth connect was not run |
| 2026-12-16 | #1008 (931c873a6, then 8f143d8e1) | Connect page sent `Referrer-Policy: no-referrer`, so browsers posted `Origin: null` and `/slack/oauth/authorize` always answered `slack_oauth_origin_mismatch`. The second commit fixed CSP `form-action 'self'`, which blocked the 303 redirect to `https://slack.com` | `strict-origin` referrer policy; `content_security_policy_redirecting_to("https://slack.com")`. The existing OAuth test passed the whole time because it sent a hand-picked `Origin` header |
| 2026-12-18 | `swarajbachu/discord-connect-sends-origin` | Same bug in Discord's copy of the connect page (#1060): `no-referrer` and `form-action 'self'`, so the owner's first prod Connect stopped at `{"error":"discord_oauth_origin_mismatch"}`. Discord's OAuth test sent a hand-picked `Origin` too | Same two headers as Slack (`strict-origin`, `content_security_policy_redirecting_to("https://discord.com")`). The Discord test now derives the Origin from the page's referrer policy and checks form-action. Both connect pages should share one page helper so a third copy cannot drift |
| 2026-12-16 | #1012 | Panel never re-read the server after Connect opened the browser, so the pending Confirm only showed after a manual refresh | Poll every 3 s (up to 10 min) until a new pending confirmation arrives. Verified by owner on staging, not by a test |
| 2026-12-16 | #1021 | Plain thread replies ignored; agent questions never posted; Intern mention queued twice (`app_mention` and `message`); credit tasks created with an untracked first message, then enqueue hit `server_command_admission_required` and posted an error while the task ran | Plain replies from the task's member continue it; questions posted once and answered with `RespondInput`; only the `app_mention` copy is taken; every request is a tracked `cloud-slack-` task command. Added `reactions:write`, which existing installs lacked |
| 2026-12-16 | #1028 (d43c59079) | Existing installs lacked `reactions:write`; Slack's "Reinstall" landed on a JSON 400/401 | Record `granted_scopes` (migration 0108), `needsReconnect` and `missingScopes`, a Reconnect button, reinstall page that points to Settings |
| 2026-12-16 | #1027 (1b6027bb7, 17ebddf09) | Multi-Intern channel routing was written as migration 0108, colliding with #1028's 0108 that staging had already applied | Renumbered to `0109_slack_channel_interns.sql` before merge |
| 2026-12-17 | found on prod; fixed by #1040 | Nested-actor org-access rejection from #911: every Slack `messages.send` to an organization computer is marked `state=rejected`, `category=organization-access-revoked`, `ever_leased=false` on its first lease, because `envelope["actor"]["subject"]` is absent for `{"kind":"slack","member":{...}}`. Personal computers skip the check, so personal Slack tasks kept working | #1040: one `CommandActor`/`command_principal` resolver in `crates/protocol/src/cloud_commands.rs` used by every reader; one `admit_command_sender` run before Slack creates anything and again at lease; `rustRefusedLaunch` release of a computer whose first Slack request is refused; plain Slack failure text. See [command-sender-identity.md](command-sender-identity.md) |
| 2026-12-17 | found on prod; fix on `swarajbachu/slack-command-delivery` | Missing Slack label: owner's Slack message rendered as a plain user bubble. Two code facts on main: (1) the task-command path used for server-command chats and Interns (`slack/worker.rs` ~585, `slack/interns.rs` ~484) builds `wire::Input` with no `source`, so the runtime never receives `MessageSource::Slack`; (2) `attach_command_authors` cannot resolve a nested Slack actor | (2) fixed by #1040. (1): `wire::Input.source` (server-set; clients get `cloud_task_message_source_not_allowed`), sealed by `task_seal_queued_tx` with the Slack actor only for runtimes advertising `rust-slack-session-source-v1`; older runtimes keep the member actor |
| 2026-12-17 | found on prod; fix on `swarajbachu/slack-command-delivery` | Desktop follow-ups to a Slack-started chat refused twice with `server_command_admission_update_required` (03:28:02Z): Slack created connection-backed chats as `mailbox-v1`, which refuses desktop task commands | Slack asks `launches_server_admitted` (the same decision the desktop reads from the launch context) and creates `server-admitted-v2` chats whenever the desktop would. The request is the chat's first turn, so #1036's start alongside checkout applies (it needs an initial task); the chat is named for the request; `mailbox-v1` only when the server or the provider's computers can't take server commands (SLACK-19) |
| 2026-12-17 | found on prod, no merged fix | Missing Slack label: owner's Slack message rendered as a plain user bubble. Two code facts on main: (1) the task-command path used for server-command chats and Interns (`slack/worker.rs` ~585, `slack/interns.rs` ~484) builds `wire::Input` with no `source`, so the runtime never receives `MessageSource::Slack`; (2) `attach_command_authors` cannot resolve a nested Slack actor | (2) is in the same in-progress branch. (1) needs a source carried through task commands; not started |
| 2026-12-17 | found on prod, unconfirmed | Desktop follow-ups to a Slack-started chat refused twice with `server_command_admission_update_required` (03:28:02Z) | Under investigation on the same branch (`create_slack_workspace` in `crates/cloud/src/runtime/creation.rs`) |
| 2026-12-17 | found on staging; fix on `swarajbachu/slack-replies-to-others` | In an Intern's Slack thread the owner replied "@shashank brooooo" to a teammate. Since #1021 every unmentioned thread reply reaches the Intern, so it answered a message that wasn't for it. The desktop transcript showed the raw `<@U0CH5P4HC5C>` id | One predicate, `mentions::addressed_to_others`, used by the three reply paths (Intern thread fallback in `interns::intern_event`, task follow-ups in `http::followup`, linked threads in `links::route`): a reply that mentions someone and not Zuse starts nothing. The Intern's next request in the thread carries those replies under `slack::BETWEEN_PEOPLE` (stripped from the bubble by `InternRequest::parse`). `Slack::readable` turns mention ids into names (cached `users.info`/`conversations.info`, "@someone" fallback) for the request, thread context and linked inbox. Guide updated |
| 2026-12-21 | found on prod; fix on `swarajbachu/slack-events-survive-automation-failure` | Legion's Slack mentions never started anything (no 👀, no job, no log). Every event for team T077KF05W2U answered `503 automation_delivery_unavailable`: the shared event URL first hands the event to the legacy automation intake (`automation_slack_ingress`), whose old `api_slack_installations` record for that team no longer opens, and its error was returned with `?`, so the Zuse path never ran and Slack gave up retrying. Found by posting a signed probe event from the host | Automation intake failure is logged (`Slack automation intake failed; the event still reaches Zuse`) and never refuses the event (SLACK-22). The broken legacy record itself still needs a look |
| 2026-12-21 | found on prod (Legion, team Intern in #crypto); fix in #1203 | A long spec message reached the Intern cut mid-card and it asked the author to resend. `slack/channel.rs` cut every message an Intern reads from a channel or thread at 4,000 characters with a bare "…". Related caps: between-people replies dropped silently past 8,000 bytes (one long reply dropped all of them), a linked-thread reply over 40,000 bytes was ignored, a request over 40,000 bytes was refused even when it was under Slack's 40,000 characters, and a plain task's thread context over 40,000 bytes refused the whole request | `slack/context.rs`: a message stays whole up to Slack's own limit (40,000 characters), the whole read or quoted context is bounded instead (newest kept), and anything left out or cut says so in the text the agent reads |
| 2026-12-21 | found on prod (Legion); fix in #1203 | A mention arrived while the team computer slept. It woke, renewed its credential and reconnected, and the just-started turn ended `cancelled / turn-interrupted`. The worker treated any failed task status as final and posted "The task could not finish. Open Zuse to inspect it before retrying." with a warning | A turn the computer interrupted (`turn-interrupted` with no stop sent by a person, or `RuntimeLost`) is sent again once under a new, stable command id in the same thread; a second interruption, and every other failure, gets plain words by cause (`intern_chat::task_end`). The task status now carries `deliveryCategory` so an access refusal reads as one |
| 2026-12-21 | found by the owner; fix on `swarajbachu/interns-post-files-to-slack` | A team Intern told the owner "My Slack tool only posts text, so I can't attach an image file": `intern_slack` post had no way to carry a file, so rendered card images could not reach the channel | `intern_slack` post takes `files` (absolute paths). The engine checks them, asks the server for Slack's upload URLs (`prepareFiles`, `files.getUploadURLExternal`), sends the bytes from the computer straight to Slack, and the post shares them with `files.completeUploadExternal` in the same channel or thread. New scope `files:write`; installs without it post the text with a reinstall note (SLACK-25; numbered SLACK-23 on its branch, renumbered when the integration merged) |
| 2026-12-22 | found by the owner (Diogo, a Slack member with no Zuse account, mentioned a team Intern: "wiz 2.0 pick this up"); fix on `swarajbachu/slack-anyone-can-message-intern` | The worker refused every Intern request from a Slack user without a linked Zuse member with "Connect your Slack account from Zuse → Settings → Cloud → Slack so this Intern knows you're on its team". A team Intern already acts as its owner on every turn (#1203), so the sender's own Zuse identity was never what ran it | An unlinked sender whom Slack (`users.info`) confirms as a full member of the installed team is processed as the routed team Intern's owner (`interns::intern_owner_access`, the same `runtime_actor` that `acting_person` uses) through the owner's admission, seat and plan checks; routing among several Interns resolves each computer as its own owner. The sender's Slack id stays on the job and their name in the request. Bots stay silent; guests and Slack Connect people from another team are told only members of this Slack workspace can message the Intern; a personal Intern says it is personal. Plain Slack tasks still ask to connect (SLACK-26) |
| 2026-12-24 | `swarajbachu/codex-question-card`; found while making Codex's questions cards again, before it shipped | A turn that waits for an answer holds back what other people send from Slack. With Codex's question a card, somebody who never answered it would have blocked the Intern for everybody else in the channel. As plain text the question had ended the turn, so a mention got through | Once a mention in another thread is accepted, the server closes the open question of an Intern on Codex, as the phone's Dismiss does, and the mention runs next (SLACK-28). Other agents keep a mention waiting, as before |
| 2026-12-30 | found by the owner in a team's Slack; fix on `swarajbachu/slack-teammates-and-files` | Two refusals in one thread. A teammate without a Zuse account who wrote "@Zuse" got "Connect your Slack account from Zuse…": SLACK-26 had opened Interns to everybody in the Slack workspace, plain requests not. The owner's own "@Zuse fix this" got "This thread contains files that this runtime cannot import yet": the thread's first message holds a screen recording, and any file in a thread or request refused it, though chats have taken files since direct uploads | A plain request in a team's Slack runs on the thread's account, the sender's own when linked, otherwise that of whoever connected Slack (SLACK-30). A small Worker of ours copies attached files from Slack straight into the chat's storage; one that can't come along is named to the agent and the request runs (SLACK-29) |

#921 is not a Slack change (marketing rebrand); it is listed here only because
it was suspected.

## Root causes

1. **Identity has two shapes and no owner.** #911 wrapped the member inside a
   Slack actor. Each reader parsed the raw JSON on its own: the runtime learned
   the nested shape, three server readers did not. Nothing forces a new actor
   kind through one resolver, so adding a kind silently breaks every reader
   that was not updated.
2. **Tests stop at the seam.** The Slack PG suite asserts the job reached
   `enqueue`; the lease suite only enqueues app-sent commands. The bug lived in
   the hop between them (enqueue as Slack, then lease on an org computer), and
   only on team workspaces, which the Slack happy-path tests do not use.
3. **Tests modelled the request, not the browser.** The OAuth test chose its
   own `Origin` header, so headers that make a browser send `Origin: null` or
   block the redirect could never fail it.
4. **Two input paths, one label.** Mailbox `messages.send` carries a
   structured `source`; server-admitted task commands carry only text. Every
   feature that moved Slack onto task commands (#917 Interns, #1021 credit
   chats) dropped the label without any test noticing.
5. **Slack could not be exercised on staging.** Staging ran without a Slack
   app until mid-December, the release gate stops before Slack's sign-in, and
   the real flow needs a human to type a mention. Several fixes were merged
   with "owner verifies on staging" or "live Slack not verified".
6. **Scope and schema drift.** Adding a bot scope without a reconnect path
   stranded every existing install (#1021 then #1028). Parallel Slack PRs
   picked the same migration number (#1027 and #1028).

## Fixes that worked / fixes that didn't

Worked:
- #1008 changed the two headers at the source and kept the exact origin check.
  Loosening the origin check would have been the wrong fix.
- #994 replaced four copies of the readiness filter with one predicate used by
  desktop, web, connect and worker. The bug could not recur in only one path.
- #1028 made required scopes a single list (`BOT_SCOPES`) that both the OAuth
  request and the reconnect check read, and recorded granted scopes so the app
  can tell the member what to do.
- #1021 made every Slack request a tracked task command, so a credit task's
  result is always picked up.

Didn't, or only partly:
- #911 updated one reader of the actor shape (runtime) and not the others. A
  per-reader patch for the nested actor (adding `["member"]` lookups in
  `command_lease` only) would repeat that mistake; the in-progress fix uses one
  resolver and deletes the ad-hoc reads, per the architecture-over-patches rule.
- #1012 fixed the Confirm panel with polling but proved it only by eye; no
  regression test exists.
- #1021 and #917 moved Slack onto task commands with the author and channel
  only in prompt text. That keeps the agent informed but loses the label.
- The OAuth test in `slack/tests.rs` passed through both #1008 bugs. It now
  derives the Origin from the page's own policy (see SLACK-1).

## Invariants

| ID | Invariant | Enforced by | Status |
| --- | --- | --- | --- |
| SLACK-1 | The Connect page's own form POST passes the authorize origin check as a browser sends it, and the page's CSP `form-action` allows the redirect target (Slack) | `crates/cloud/src/slack/tests.rs` `slack_oauth_is_browser_bound_single_use_and_disconnect_is_member_scoped` (Origin derived from the page's `referrer-policy`; CSP `form-action` checked against the 303 `Location` origin) | ADDED |
| SLACK-2 | The connect CSP lists the provider origin and changes nothing else | `crates/browser-page/src/lib.rs` `redirecting_policy_lists_the_provider_for_form_posts` | TESTED |
| SLACK-3 | A foreign Origin or another browser's cookie cannot authorize or finish a Slack sign-in; a sign-in is single use | `crates/cloud/src/slack/tests.rs` `slack_oauth_is_browser_bound_single_use_and_disconnect_is_member_scoped` | TESTED |
| SLACK-4 | A Slack message from an active team member to an organization computer is leased and delivered, not revoked; the same message from a member who left the team is rejected with `organization-access-revoked` | `crates/cloud/src/github/native/departure_tests.rs` `departure_closes_gateway_and_rejects_queued_author` (`slack-request`, `slack-pending-departure`), #1040 | TESTED |
| SLACK-5 | Every reader of a command envelope's `actor` resolves the member through one resolver that accepts both shapes (`{subject,...}` and `{"kind":"slack","member":{...}}`) and refuses unknown kinds or fields | `crates/protocol/src/cloud_commands.rs` `every_actor_kind_resolves_to_its_member`; source guard `scripts/test_command_sender_reads.py`; runtime side `slack_identity_retains_organization_member_authority`, #1040 | TESTED |
| SLACK-6 | The runtime binds the Slack member into the execution identity on org computers and rejects billing members, other orgs and nested Slack-in-Slack | `crates/cloud-runtime/src/mailbox.rs` `slack_identity_retains_organization_member_authority` | TESTED |
| SLACK-7 | Team Slack access is re-checked per message: owner, admin, developer and member can run, billing and inactive members cannot, and the install's workspace must match | `crates/cloud/src/slack/tests.rs` `linked_member_uses_the_selected_tenant_and_rechecks_membership`; `a_teammate_messages_a_team_intern_from_slack_and_an_outsider_is_refused` | TESTED |
| SLACK-8 | A Slack-originated message shows its Slack label (author, channel) in the chat on the mailbox path and on server-admitted chats, as their launch or a follow-up; only the server's Slack intake may set it, and only computers that advertise `rust-slack-session-source-v1` get the Slack marker. Intern turns keep the Intern label (local Intern parity) | `crates/cloud-runtime/src/mailbox/rejection_tests.rs` `a_slack_request_on_a_team_computer_keeps_its_slack_label` (mailbox), `a_slack_run_keeps_its_slack_label_only_with_the_slack_marker` (task commands); `crates/cloud/src/runtime/admission_batch/tests/queue_drain.rs` `slack_requests_keep_their_label_only_on_computers_that_read_it` (follow-ups: client refused, old computer gets the member, new computer gets the Slack marker); `crates/cloud/src/managed_bases/slack_launch.rs` `a_slack_request_launches_a_server_admitted_chat_like_the_desktop` (launch) | TESTED |
| SLACK-19 | A Slack request launches its chat the way the desktop does: server-admitted whenever the desktop would be (`launches_server_admitted`), started alongside its checkout (`rustFastStartVersion`), named for the request as written, with the request as the chat's first turn (tracked by its launch command and never sent again as a follow-up) | `crates/cloud/src/managed_bases/slack_launch.rs` `a_slack_request_launches_a_server_admitted_chat_like_the_desktop`. The worker's "never resent" half (`Event.result_command`, thread row and job saved in one transaction) has no DB test: the Slack fixture has no managed base | TESTED |
| SLACK-9 | Signed retries and duplicate deliveries create exactly one chat and one command; the mailbox payload keeps the Slack source | `crates/cloud/src/slack/tests.rs` `slack_signed_retries_restart_create_one_run_and_preserve_source` | TESTED |
| SLACK-10 | Bad signatures never start runs; unknown Slack users never start plain (non-Intern) runs in a personal account's Slack (team Interns: SLACK-26; plain requests in a team's Slack: SLACK-30) | `crates/cloud/src/slack/tests.rs` `slack_bad_signatures_and_unknown_members_never_start_runs` | TESTED |
| SLACK-11 | Plain thread replies continue a task only for the member who started it | `crates/cloud/src/slack/tests.rs` `unmentioned_replies_continue_a_task_thread_only_for_its_member` | TESTED |
| SLACK-12 | An agent question is posted once in the thread and the next reply answers it | `crates/cloud/src/slack/tests.rs` `an_agent_question_is_asked_in_the_thread_and_the_reply_answers_it` | TESTED |
| SLACK-13 | Requests to chats that take server commands become tracked task commands | `crates/cloud/src/slack/tests.rs` `chats_that_take_server_commands_get_slack_requests_as_task_commands` | TESTED |
| SLACK-14 | Missing scopes are computed from the one required list; reconnect keeps the link and settings without a new Confirm; a new user still confirms | `crates/cloud/src/slack/tests.rs` `missing_scopes_compare_against_the_one_required_list`, `reconnect_records_scopes_and_keeps_the_link_without_a_confirmation`, `a_new_slack_user_still_waits_for_confirmation_and_repeats_do_not_pile_up`; `crates/viewport/src/slack_settings.rs` `reconnect_finishes_when_the_listed_link_has_current_permissions` | TESTED |
| SLACK-15 | Managed-base projects (state `connected`) are offered as Slack repositories | `crates/protocol/src/slack.rs` `managed_projects_are_ready_while_their_state_stays_connected`; release gate flow 4 `crates/ui/src/shell/release_gate/settings_flows.rs` `slack_panel` (skips when staging has Slack off) | TESTED |
| SLACK-16 | Shared channels route by Intern name or number and keep follow-ups with the thread's Intern; mentions are not queued twice | `crates/cloud/src/slack/tests.rs` `shared_channel_menu_names_numbers_and_thread_affinity`, `cloud_channel_routes_mentions_and_owned_replies_without_a_desktop_inbox`; the mention copy is dropped in `a_intern_reads_its_channel_and_unasked_posts_stop_until_someone_answers` and `unmentioned_replies_continue_a_task_thread_only_for_its_member` | TESTED |
| SLACK-17 | After Connect opens the browser, the panel shows the pending Confirm without a manual refresh | MISSING by unit test (timer-driven UI, which `testing.md` keeps out of unit tests). Covered only by the real-app check in the checklist below | MISSING |
| SLACK-18 | A Slack request that ends without a result tells the member what happened in plain words by cause, never "could not finish" or an internal code: interrupted by the computer (after the one retry), stopped by a person, access changed, agent sign-in refused, model busy, never started, anything else. A mailbox delivery that was refused does the same (`delivery_failure`) | `crates/cloud/src/slack/tests.rs` `an_interrupted_request_is_sent_again_once_and_failures_read_by_cause`, `slack_failures_read_as_what_to_do_never_as_codes` | ADDED |
| SLACK-20 | A thread reply that mentions someone else and not Zuse never starts a turn (Intern threads, task threads, linked threads); one that mentions no one, or Zuse with others, still does. The Intern's next request in that thread lists those replies as context | `crates/cloud/src/slack/mentions.rs` `a_reply_that_mentions_someone_else_is_between_people`; `crates/cloud/src/slack/tests.rs` `a_reply_to_someone_else_in_a_intern_thread_is_context_not_a_request`, `linked_thread_replies_route_only_for_the_linked_member`; `crates/protocol/src/slack.rs` `a_slack_request_round_trips_with_and_without_a_channel_name` | TESTED |
| SLACK-21 | Slack mentions reach chat text and the agent as names (`@name`, `#channel`, `@group`), never as raw ids; an unknown person reads as "@someone" | `crates/cloud/src/slack/mentions.rs` `mentions_read_as_names_and_never_leak_an_id`; `crates/cloud/src/slack/tests.rs` `a_reply_to_someone_else_in_a_intern_thread_is_context_not_a_request` | TESTED |
| SLACK-22 | A failing automation intake on the shared event URL never refuses a Slack event: Slack gets 200 and the mention still becomes a job | `crates/cloud/src/slack/tests.rs` `a_failing_automation_intake_never_drops_a_mention` | ADDED |
| SLACK-23 | A Slack message reaches the agent whole up to Slack's own limit (40,000 characters) on every path (Intern channel and thread reads, between-people context, linked-thread replies, requests, plain-task thread context); what is bounded is the whole read or context, newest first, and anything left out or cut says so in the text | `crates/cloud/src/slack/context.rs` `a_long_slack_message_reaches_the_agent_whole_and_any_cut_says_so` | ADDED |
| SLACK-24 | A chat app sends a request once and never again. The server alone runs a lost turn again; while it does, the request is on its way. A turn it leaves interrupted is told once, in words. | `crates/cloud/src/slack/tests/server_path.rs` `slack_waits_for_the_servers_retry_and_never_sends_again`; `crates/cloud/src/slack/tests.rs` `a_chat_app_never_sends_a_request_again_and_failures_read_by_cause` | ADDED |
| SLACK-19 | A request routed to an Intern with a persona never shows Slack's assistant status (always the app's name and icon): its loading line is one thread message posted as the persona, and the reply or the failure text replaces that same message with `chat.update`. A request that ends without a reply (Intern unlinked meanwhile) deletes it, and a reply that only answers the agent's question posts none. Plain Zuse requests, and installs without `chat:write.customize`, keep the assistant status | `crates/cloud/src/slack/tests.rs` `a_intern_request_loads_as_its_persona_and_the_reply_replaces_that_message`, `a_failed_intern_request_replaces_its_loading_message`, `an_unlinked_intern_request_removes_its_loading_message`, `a_intern_without_the_customize_scope_keeps_the_loading_status`; plain Zuse with every scope granted: `slack_signed_retries_restart_create_one_run_and_preserve_source` | ADDED |
| SLACK-19 | A request routed to an Intern keeps Slack's own loading status (`assistant.threads.setStatus`) and sends it with the Intern's `username`/`icon_url`, through the same `persona_fields` as its replies, when the install granted `chat:write.customize`. Without that scope, and for plain Zuse requests, the status carries no override. Whether Slack renders the override on the status is checked only in real Slack | `crates/cloud/src/slack/tests.rs` `a_intern_requests_loading_status_carries_its_name_and_icon`, `a_intern_without_the_customize_scope_shows_the_apps_status`; plain Zuse with every scope granted: `slack_signed_retries_restart_create_one_run_and_preserve_source` | ADDED |
| SLACK-25 | An Intern's files reach Slack only through Slack's external upload: the server hands out Slack's upload URL and a sealed ticket bound to the Intern and channel, the computer sends the bytes straight to Slack (never through the API or Postgres), and the post shares them in the same channel or thread. Only images and common documents up to 25 MB, ten per post, get an upload URL. An install without `files:write` (recorded scopes or Slack's `missing_scope`) never fails the post: the text goes out with a note that an admin must reinstall Zuse in Slack | `crates/cloud/src/slack/tests.rs` `a_intern_posts_an_image_in_a_thread_through_slacks_upload_url`, `an_install_without_files_write_still_posts_the_text_with_a_reinstall_note`, `files_outside_the_type_and_size_limits_get_no_upload_url`; `crates/engine/src/interns/slack.rs` `files_slack_cant_take_leave_the_text_with_a_note`, `files_are_checked_on_the_computer_before_anything_is_sent`; `crates/protocol/src/slack.rs` `only_images_and_documents_under_the_cap_can_be_posted` | ADDED |
| SLACK-26 | Anyone in the installed Slack workspace can message a team Intern, linked or not. An unlinked sender counts only when Slack's `users.info` says they are a full member of the installed team (same `team_id`, not a guest, deactivated or Slack Connect stranger); their mention or thread reply runs as the routed Intern's owner through the owner's admission, seat and plan checks, and keeps the sender's Slack id on the job and their name in the request. Bots are never answered; outsiders get a plain reason and nothing is created; a personal Intern stays its owner's; plain Slack tasks: SLACK-30. Linked senders are unchanged | `crates/cloud/src/slack/tests.rs` `anyone_in_the_slack_workspace_messages_a_team_intern_as_its_owner` (mention and thread reply), `outsiders_are_refused_and_bots_ignored_by_a_team_intern`, `only_full_members_of_the_installed_team_count_as_its_people`, `cloud_channel_routes_mentions_and_owned_replies_without_a_desktop_inbox` (personal Intern); linked senders: `a_teammate_messages_a_team_intern_from_slack_and_an_outsider_is_refused` | ADDED |
| SLACK-27 | A request another message joined gets its real answer, once. Two requests of one thread that ran in one turn get one answer and one short line, never the same text twice. No text says that the computer restarted unless it did. A runtime up to 0.29.4 still ends the joined request early: its answer is only in the chat in Zuse, and Slack says so. That exception (`runtime/messages/legacy.rs` `another_joined`) goes once every computer has the newer runtime. | `crates/cloud/src/slack/tests/server_path.rs` `two_requests_in_one_turn_are_answered_once`, `a_request_another_message_joined_on_an_older_computer_never_reads_as_a_restart` | ADDED |
| SLACK-28 | An unanswered question of an Intern on Codex doesn't block a mention from another thread. The mention is accepted first; then the question is closed without an answer, once, by a command named after the question. A permission is never closed, nor a question asked in the mention's own thread, nor another agent's. An answer that comes afterwards in the thread that was asked is a message in its own words, also before the computer has said that the question is closed. A mention that got into the turn before the question was asked: ZAP-86. | `crates/cloud/src/slack/tests/server_path.rs` `a_mention_elsewhere_closes_an_unanswered_codex_question_once`, `a_mention_elsewhere_closes_nothing_else`, `a_question_closes_only_for_a_message_that_was_accepted` | ADDED |
| SLACK-29 | A file attached in Slack, to the request or to the thread messages it reads, reaches the chat as an attachment. Its bytes go from Slack through our Worker into object storage, never through the API or Postgres, and the bot token goes only to `files.slack.com`. No file refuses or holds back a request: too large, too many, or unreadable after four tries, it is named in what the agent reads. That holds for a new chat whose first message already declared it, and an option picked in an answer stays that option | `crates/cloud/src/slack/tests/attachments.rs` `files_attached_in_slack_reach_the_chat_and_never_hold_it_back`, `a_new_chat_goes_on_without_a_declared_file_that_was_lost`, `a_refused_start_is_forgotten_unless_its_chat_exists`, `what_a_computer_takes_never_refuses_the_request`, `a_thread_that_already_holds_files_starts_a_task_with_them`, `a_files_name_size_and_place_decide_whether_it_comes_along`, `our_worker_seals_a_part_as_a_computer_opens_it`; `crates/cloud/src/intern_chat/questions.rs` `a_note_joins_an_answer_in_own_words_and_never_a_picked_option`; `infra/cloud/attachments/worker.test.mjs` | ADDED |
| SLACK-30 | In a Slack workspace connected to a team, any full member of it can start and continue plain tasks. A thread always runs on the account it was started on; a new one on the sender's when linked, otherwise on that of whoever connected Slack. Guests, people from another team and bots never start one; a personal account's Slack stays its owner's. Plain replies continue a thread only for the person who started it | `crates/cloud/src/slack/tests/attachments.rs` `a_teammate_without_a_linked_account_asks_as_whoever_connected_slack`, `plain_replies_continue_a_thread_for_the_teammate_who_started_it`; `crates/cloud/src/slack/tests.rs` `slack_bad_signatures_and_unknown_members_never_start_runs` | ADDED |

## Before you touch Slack, read this

1. Read `internal-docs/slack-app.md` and this file.
2. If you add or change a field on a command envelope's `actor`, or a new
   actor kind: route every reader through the one resolver (SLACK-5). Grep
   `crates/cloud/src` and `crates/cloud-runtime/src` for `["actor"]`,
   `actor["subject"]` and `"membershipId"` and leave no ad-hoc read.
3. If you add a new way for Slack text to reach an agent (a new command kind,
   task commands, Intern relay), make it carry the Slack source and add the
   SLACK-8 assertion for that path.
4. Test the seam on a team workspace, not only personal: Slack ingress, then
   enqueue, then `command_lease` on an organization computer (SLACK-4).
   Personal computers skip the org re-check and hide this class.
5. Browser pages: test the headers the browser acts on (referrer policy, CSP
   `form-action`, cookies), not a request you built by hand (SLACK-1).
6. Scopes: add to `BOT_SCOPES` and `apps/cloud/slack-manifest.example.yaml`
   together, and confirm that existing installs see Needs updated permissions
   and a working Reconnect.
7. Migrations: check `crates/cloud/migrations` on origin/main and on open Slack
   branches before picking a number, and register it in
   `infra/cloud/database.py`.
8. Before merging and again after the prod rollout, run the AGENTS.md Slack
   flow in real Slack against staging (then prod), on a team workspace and a
   personal one, with screenshots under `.context/screens/`:
   - @mention Zuse in a channel;
   - get a threaded reply with the result;
   - reply in the thread without mentioning Zuse;
   - get an answer in the thread.
   Also open the chat in the desktop app: the Slack message carries its Slack
   label, and a follow-up typed in the desktop is accepted.
9. If you touched Connect or Reconnect, connect from Settings → Cloud → Slack
   in the real app: the browser page reaches Slack, the Confirm appears in the
   panel without refresh, and the row shows Connected.
10. A scripted replay of a signed event to `/slack/events` is useful, but
    report it as a replay and **not verified**. Only a real mention counts.

## Related

- [command-sender-identity.md](command-sender-identity.md): the nested-actor rejection and the stuck computer it left, as its own class.
- [cloud-intern-parity.md](cloud-intern-parity.md)
- [version-skew.md](version-skew.md)
- [machine-cost.md](machine-cost.md)
- [updates.md](updates.md)
- [base-runtime-rollouts.md](base-runtime-rollouts.md)
- [runtime-killed-by-agent-work.md](runtime-killed-by-agent-work.md)
- [wrong-merge-base.md](wrong-merge-base.md)
- [startup-speed.md](startup-speed.md)
- [verification-gaps.md](verification-gaps.md)
- [reconnect.md](reconnect.md)
- [../slack-app.md](../slack-app.md)
