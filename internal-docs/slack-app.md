# Slack app

The Rust Slack application runs inside `apps/cloud` (`zuse-cloud-api serve`).
`crates/cloud/src/slack` owns OAuth, signature verification and durable delivery;
the hosted runtime still owns execution and writable conversation history.

```text
Settings → Cloud → Slack
  select Personal / an accessible organization, repository and model
  authenticated host RPC → cloud API → browser-bound OAuth confirmation
  pending link → confirmed by the same Zuse account in Settings → member link
Slack mention / new DM
  HMAC + timestamp check → encrypted PostgreSQL job (acknowledge immediately)
  member/account + thread binding → idempotent cloud create
  encrypted messages.send mailbox command → runtime admission + transcript
  runtime completion receipt keyed by submitted message ID
  encrypted checkpoint → Slack thread reply update
```

## Reference and behavior

Verified against the original `apps/slack/src`, its `infra/api/src/slack` adapter,
`packages/contracts/src/{cloud-api,cloud-workspaces,session}.ts`, and PRs
[#880](https://github.com/swarajbachu/zuse/pull/880),
[#895](https://github.com/swarajbachu/zuse/pull/895), and
[#662](https://github.com/swarajbachu/zuse/pull/662).

Mention the app in a channel, or send a new DM, to start a task. In a task's
thread, the person who started it continues it with a plain reply; anyone else
mentions the app. A mention in a thread also arrives as a channel `message`
event, which is ignored so the request is admitted once. Untagged replies in
other threads, bot messages and message edits do not start runs. A first invitation
into an existing thread imports bounded, paginated text history as quoted,
untrusted context; normal follow-ups do not reimport it. The trigger appears
once in the provider prompt. Names use `users.info` and `conversations.info`;
missing name scopes fall back to “From Slack”. Both chat surfaces display the
sender/channel and the sender's words while preserving the full provider prompt.

Settings offers an explicit Zuse workspace picker before Slack's own workspace
selection. Personal is always a choice; organization choices come from the
server's enabled organization IDs and verified active content membership.
Membership lookup failures fail the connection instead of silently choosing
Personal. Owners and admins install for organizations; active chat-capable members
link their Slack user to that installation. One Slack team belongs to one tenant
(personal account or organization); connecting from another returns
`slack_team_bound_to_another_workspace`. Members cannot replace bot credentials.
Confirmation and task/result delivery recheck membership. In a personal
account's Slack only its linked member can use that account; in a team's, see
"Who a request runs as". A thread never moves to another account. Disconnect removes that member's link; it does not uninstall the
Slack application or cancel an accepted task. Other members' links remain intact.

Only ready cloud repositories with an attested `rustSlackVersion` (at least 1 for Personal, 2 for organizations) image are
selectable. Rebuild existing images to gain attribution and completion receipt
support. Slack attribution adds a `messageSource` message part; Slack transcript
projection reads require updated native/browser clients. Agent/model choices use
the existing cloud catalog. Selecting a model
does not connect its provider credentials. Tasks use the runtime's automatic
review posture.

Receipt and progress are a reaction and the thread's loading status rather than
interim messages: 👀 on the request and `assistant.threads.setStatus` (accepts
`chat:write`; refreshed about every 90 seconds while the task runs), then the
result in the thread and ✅, or ⚠️ when it did not finish cleanly. Installs
without `reactions:write` keep the earlier “Preparing…”/“Task accepted”
progress message, edited into the result. Questions and approvals the agent
asks mid-turn are posted once in the thread, read from the saved projection
while polling. The next reply in that thread is delivered as the answer
(`zuse.session.respond-input`, or a task-command `RespondInput` for Interns)
instead of a new request: an option number or label picks it, yes/no answers an
approval, anything else is the answer's own text, and several questions take
one line each. Computers without session commands receive the reply as a
message.

Chats that take commands through the server (credit tasks) are created
without a first message. Every request, the first included, is queued as a
`cloud-slack-` task command after creation, so its completion receipt is
recorded and it carries the thread's attribution (in the text) and context.

## Linked chats

A Zuse chat on a desktop engine can be linked to a Slack channel. Linking posts
a parent message ("{title} · Started from Zuse by {member}") and the chat's
finished replies are posted into that thread, optionally under a persona (a
display name plus an avatar rendered by the cloud, used for Interns).
Replies the linked Slack member writes in that thread wait in an inbox the
engine polls and acknowledges. Nothing runs in the cloud runtime; the existing
installation token and member links are reused.

- Only a Slack user with a member link to the caller's account and actor may
  talk to the chat. Other people's replies in a linked thread are dropped and
  never start a Slack task. A mention plus its `message` event queue once
  (deduplicated by message timestamp and by event ID). The bot mention is
  stripped; attachments are not forwarded. Unlinked threads, DMs and
  top-level mentions keep the behavior above. Turning sync off stops posting
  and queueing; thread mentions then fall back to the normal task flow.
- The events endpoint does one extra indexed lookup for channel thread replies
  and no network call before acknowledging. Names are resolved when the inbox
  is read.
- Thread replies only arrive as events in channels the bot belongs to, so
  linking joins a public channel (`channels:join`) and requires an invitation
  to a private one (`slack_channel_access_unavailable`). Titles, names and
  replies are escaped, so they cannot produce `<!channel>`-style mentions.
- Mirrored posts are idempotent per (link, message ID): the first post's
  timestamp is returned on retries. A claim is taken before posting; a
  concurrent retry gets `slack_post_in_progress` (409) and a claim older than
  a minute without a timestamp is taken over (a crash between posting and
  recording can duplicate one reply, as with progress replies).
- Inbox payloads are AES-GCM sealed with AAD bound to the link and message
  timestamp. Unread replies are swept after seven days; removing a link or
  uninstalling the app deletes its receipts and queued replies.

Authenticated routes (scoped to the caller's account and actor): `GET
/v1/cloud/slack/channels`, `GET /v1/cloud/slack/links?chatKey=`, `POST
/v1/cloud/slack/links`, `POST /v1/cloud/slack/links/{update,remove,post}`,
`GET /v1/cloud/slack/inbox` (oldest first, 50 at a time) and `POST
/v1/cloud/slack/inbox/ack` (at most 100 sequences). Error codes:
`slack_member_required`, `slack_chat_already_linked`, `slack_chat_link_not_found`,
`slack_channel_access_unavailable`, `slack_persona_invalid`, `slack_post_empty`,
`slack_post_in_progress`, `slack_rate_limited`. Public: `GET
/slack/avatars/{mascot}/{color}.png` renders a 512×512 PNG (cached a day).

Linked chats add the bot scopes `channels:join`, `chat:write.public` and
`chat:write.customize` and the events `message.channels` and `message.groups`.
Reactions need `reactions:write`; until an install is re-authorized with it,
progress stays as thread messages.
Update the app from the manifest; existing installations must be re-authorized
before linking or personas work.

The bot scopes Zuse asks for live in one list (`BOT_SCOPES` in
`crates/cloud/src/slack/mod.rs`). Each install or reconnect records the scopes
Slack granted (`granted_scopes`, migration 0108); `GET /v1/cloud/slack` reports
`needsReconnect` and `missingScopes` per connection, and an install from before
scopes were recorded counts as needing a reconnect. Settings → Cloud → Slack
then shows **Reconnect** on that row (and in every connection's "…" menu). It is
the ordinary Connect flow without disconnecting: when the Slack user who signs
in is already linked to the Zuse account that started it, the callback applies
the fresh install directly, with no Confirm step, and the link keeps its
repository, agent, model and revision. A different Slack user still waits for
Confirm. Reinstalling from Slack's own app page reaches the callback without
Zuse's sign-in state; it shows a page pointing to Reconnect in Zuse.
Apply **0108_slack_granted_scopes.sql** before deploying the server, which
refuses to enable Slack without it.

## Deployment

1. Apply `crates/cloud/migrations/0104_slack_workspaces.sql` through
   `infra/cloud/database.py`. It creates the Rust tables if absent, adopts a
   prior manual 0009/0010 installation, and grants application table/sequence
   access. The old checksums remain accepted in the optional ledger. Existing
   `api_slack_*` data is preserved for automation delivery; the two legacy installs
   reconnect for the Rust task flow. No encrypted legacy credentials are imported.
   Historical Rust installations are bound to their linked account; an install
   with multiple account scopes fails migration for explicit operator resolution.
   The managed ledger is `zuse_cloud_schema_migrations` in each deployment schema.
2. Configure `ZUSE_SLACK_ENABLED=true`, `SLACK_CLIENT_ID`, `SLACK_CLIENT_SECRET`,
   `SLACK_SIGNING_SECRET`, and `ZUSE_SLACK_REDIRECT_URI` (an HTTPS URL ending in
   `/slack/oauth/callback`). These belong only to the cloud service.
3. Existing runtime creation, billing, identity, encryption and transcript object
   storage must be configured. `ZUSE_CLOUD_CREATE_ACCOUNTS` explicitly includes
   each enabled Personal account owner or `organization:<id>`. Organization
   membership, sharing, credentials and billing use the ordinary chat guards.
4. Rebuild and attest the runtime image (Slack version 2 for org runs). The image manifest reports Slack support;
   the image worker preserves that capability in build settings.
5. Create the Slack app from `apps/cloud/slack-manifest.example.yaml` with your
   service origin, and copy its client ID, client secret and signing secret into
   the configuration from step 2.
6. Start the existing cloud API and allocation worker. The API starts its durable
   Slack worker only when enabled; missing secrets/schema/runtime/transcript
   prerequisites fail startup. No client receives an installation token or secret.
7. With the API running, configure the event request URL (Slack verifies it
   against the live `POST /slack/events` endpoint before saving) and the OAuth
   callback URL, then authorize the requested scopes.

Optional: `ZUSE_OPERATOR_ALERTS_SLACK=<team id>/<user id>` in `api.env` sends
every new operator alert (`zuse_rust_operator_alerts`) to that person as a
direct message from the installed app. Zuse must be installed in that Slack
workspace. Only a person is accepted, never a channel: alerts name customers'
computers. Unset, alerts stay in the table and the log.

Public ingress is `POST /slack/events`. Settings uses authenticated
`GET /v1/cloud/slack`, `POST /v1/cloud/slack/connect`, and
`POST /v1/cloud/slack/disconnect` and `POST /v1/cloud/slack/confirm`. Browser OAuth uses `/slack/oauth/{start,authorize,callback}`.
The native/browser clients call `SlackConnections`, `SlackConnect`,
`SlackDisconnect` and `SlackConfirm` through the host's account authority. Selected workspace headers
are reauthorized server-side; the host's account binding fences stale responses.

## Security and recovery

- Verify Slack's HMAC-SHA256 signature over the exact body bytes with constant-time
  comparison and a five-minute timestamp window, before decoding JSON.
- OAuth state has ten minutes of validity, is encrypted and single use, and is
  bound to an HttpOnly/Secure/SameSite browser cookie. An explicit account/repository
  confirmation and same-origin POST precede Slack authorization. Callback code
  exchange is never automatically replayed after an uncertain failure.
- Finishing Slack sign-in in a browser only creates a pending link (sealed, 30
  minutes, single use). It becomes a member link when the same Zuse account and
  actor confirm the shown Slack user and workspace through `SlackConfirm`, with
  access rechecked; a leaked start link therefore cannot attach someone else's
  Slack user. Existing links are unchanged until a confirmation succeeds.
- Bot tokens and queued request/context/result bodies are AES-GCM sealed with
  purpose/tenant/identity-bound AAD. Only safe identifiers and settings are public.
- Event ID and `(team,channel,message timestamp)` uniqueness deduplicate retries
  and duplicate delivery types. The per-thread creation request is frozen and sealed
  before creation; retries retain the original prompt, branch and model even after
  a lost response. The frozen prompt is cleared after its workspace mapping commits.
  Commands retain their IDs, timestamps and fingerprints. Admission
  ordering is per thread, while due-time scheduling prevents polling jobs from
  starving newer requests. Cloud admission remains idempotent.
- Public command enqueue strips actor metadata. Only the internal Slack path can
  set the server-owned Slack ingress marker. The runtime rejects source attribution
  without that marker; organization ingress carries the freshly authorized member identity alongside that marker.
- One PostgreSQL transaction advisory lock serializes Slack workers across API
  replicas. Slack `Retry-After` pauses the local worker; job backoff is durable.
- Completion comes from the runtime's first terminal receipt for the submitted
  user message, not adjacency, “idle”, tool output or private model reasoning.
  The last 128 completion receipts remain in the encrypted conversation projection.
- Progress uses a stable Slack `client_msg_id`; the final result updates the saved
  reply timestamp. Slack's post deduplication is best effort: a crash after posting
  but before saving its timestamp can duplicate a progress reply. It cannot duplicate
  the cloud run or mailbox command. Updates after the timestamp is saved are safe
  to repeat. A deleted or uneditable reply gets a persisted replacement intent and
  a new stable reply ID before result delivery resumes.
- Jobs stop status polling after 24 hours, become `dead` after 48 hours if delivery
  still cannot finish, and retain encrypted receipts for 30 days. Inspect phase,
  attempts and `next_at` for operational recovery; never blindly replay a completed
  command under a new ID. Expired OAuth sessions and old terminal jobs are swept in
  bounded batches. Uninstallation deletes the installation credentials and links.

## Who a request runs as

A plain request runs on a linked member's account and Slack settings. In a Slack
workspace connected to a team, everyone in it can ask: a thread stays with the
member it was started on, whoever writes in it, and a new one runs as the sender
when they are linked, otherwise as whoever connected Slack (kept with the
install's sealed credentials as `installer`; for installs from before that, the
only linked member). Slack's `users.info` must say the sender is a full member:
guests and people from another team are refused, bots are ignored. The sender's
name stays on the request. A personal account's Slack stays its owner's.

## Files people attach

```text
Slack message (files: name, size, address)
  API ── POST /copy ──▶ our Worker (infra/cloud/attachments)
                         Slack ── the file ──▶ Worker ── sealed parts ──▶ R2
  API ◀── digest, size ──┘
  message with attachments ──▶ the chat's computer reads them from R2
```

Files of the request and of the thread messages it reads come along, for plain
requests and Interns, through the same direct uploads the apps use. The API
never sees a file's bytes. A new chat declares its files with its first message,
so the Worker reads each once for its digest before the chat exists. A file
never holds a request back: over 20 MB, more than 20, or unreadable after four
tries, it is named in what the agent reads. A new chat whose first message
declared a file that then can't be stored takes that message back and sends the
request again without it. Copies go four at a time, and requests of other teams
get their turn in between. An answer to an agent's question is text alone: one in
the person's own words names its files, a picked option stays that option.

`files:read` is needed (Settings shows Reconnect without it). The API finds the
Worker at `ZUSE_ATTACHMENTS_URL` and proves itself with
`CLOUD_PUBLICATION_EDGE_TOKEN`; without the setting requests go on without their
files. Deploy the Worker first: **Publications Worker** workflow, `worker:
attachments`, per environment.

## Validation and remaining acceptance

Fixture tests exercise raw signed mention/DM/thread payloads, signature tampering
and expiry, duplicate deliveries, restart after mailbox enqueue, sender/channel
attribution, OAuth browser/CSRF/replay/expiry boundaries, workspace selection,
organization scope/access revocation and pre-allocation execution gating, cross-account thread takeover, encrypted result
correlation and token redaction. Runtime/doc/UI tests cover the attribution trust
boundary, persistent metadata, bounded terminal receipts and visible user text.

Run the focused commands recorded in the PR's Evidence section. PostgreSQL tests
are opt-in, create random private schemas on a localhost-only database, and delete
only those schemas. No production Slack, identity, provider or account credentials
are needed for fixtures.

Live Slack installation/sign-in, actual hosted provider execution, rendered native
and browser visual acceptance and production rollout remain separate acceptance
gates. Deferred from the original:
App Home account linking and repository modals, alert
automations, optional untagged follow-ups, native Slack loading indicators,
token streaming/cancellation, and the dedicated Slack sidebar mark. Legacy installations remain available to automations and reconnect for Rust tasks.
When automations use the same signing secret, `/slack/events` also admits events
to their existing durable inbox. Separate Slack apps retain their existing event
URLs. Automation token formats and `api_slack_*` queries are unchanged.

Managed bases preserve `rustSlackVersion` in their settings. Slack freezes a
connected agent credential visible to the initiating member before creating the
chat; later authorization still validates that credential. Organization Slack
messages retain member authority in mailbox execution identity. Older personal
Slack images remain usable; organization tasks require a rebuilt v2 image/base.

Personal account deletion removes its tenant installation after member links.
A personal-to-team workspace migration carries the installation binding with the
workspace; reconnect Slack to refresh the linked member's organization identity.

### Cloud Intern channels

A cloud Intern's Slack menu links one channel to its published coordinator.
`GET/POST /v1/cloud/slack/interns` takes `workspaceId` and `internId`; creation
also takes `teamId`/`channelId`, and unlinking takes `remove: true`. The caller
must have computer access; linking also requires a confirmed Slack member in
an installation whose scope owner equals the computer's owner. Bindings are
workspace records, independent of the member who made them.

Mentions in a bound channel and replies in its registered Intern threads enter
the existing durable Slack worker. Each sender's linked account and current
workspace access are checked again before delivery. Anyone in the installed
Slack workspace may message a team Intern without linking: when `users.info`
says the sender is a full member of the installed team (not a bot, guest,
deactivated account or Slack Connect person from another team), the request
runs as the routed Intern's owner (`WorkspaceChat::acting_person`) through the
owner's own admission, seat and plan checks, and keeps the sender's Slack user
id on the job and their name in the request. Personal Interns stay their
owner's; plain Slack tasks still need a linked member. Requests include the
Slack display name and team/channel/thread reference
(`slack::InternRequest`); apps parse that line and show the channel beside the
sender instead of the ids. The worker queues the
coordinator message with `ExplicitResume`; no desktop inbox is involved.
Unbound channels retain Slack task behavior. Existing task threads cannot be
converted into Intern conversations: start a new thread after linking.

Results use saved completion receipts and the Slack worker's stable message
IDs/retry handling, under the Intern's name and mascot. Worker reports wake the
coordinator as usual; its response is mirrored into the originating Slack
thread. Correlation uses the coordinator execution which created the worker,
not whichever Slack conversation happened most recently. No tool streams are
posted. Unlinking stops outstanding deliveries. One Intern currently binds one
channel. Delivery jobs expire after 48 hours (status polling times out at 24).

Multiple cloud Interns can share a channel. Apply **0109_slack_channel_interns.sql**
after 0106 and before deploying the new Slack worker. Drain old workers before
adding a second binding: they assume one Intern per channel. `@Zuse Name task`
or `@Zuse 2 task` chooses a binding; ambiguous mentions return a numbered list.
No new Slack scopes or slash commands are needed. Replies use native Slack
Markdown blocks with top-level text for notifications and accessibility.

Original release order: apply **0105_slack_cloud_interns.sql** and deploy the cloud
server; release a runtime/base with the engine's `cloud-slack-` completion
receipts (update existing coordinator computers); release desktop with the
cloud channel menu forwarding. The server handles channel bindings, ingress,
ExplicitResume admission, worker-report correlation and outbound posting. The
runtime/base change is required for replies, including on sleeping computers.
The desktop release is required only for configuring links through the UI.
No new Slack scopes are needed beyond the existing channel events/read scopes,
`users:read`, and `chat:write.customize`. Verify the app's channel message event
subscriptions for public/private thread replies and its reachable avatar URL.

### An Intern in its channel

`intern_slack` lets an Intern read recent messages or one thread, and post. The
channel always comes from its link. A cloud Intern calls
`POST /v1/cloud/workspaces/{id}/runtime/slack` with the runtime credential; an
Intern on a desktop calls `POST /v1/cloud/slack/channel` for the channel its
conversation is linked to. Private channels are read only for someone whose
linked Slack member is in them.

The engine says whether a person asked for a post: it did not if the coordinator
turn was one the engine queued (an automation, check-in or thread report), another
agent's message or pull request activity. The server bounds those posts in `zuse_rust_slack_intern_posts`:

- one per turn, whatever the retry says;
- after `slack::UNPROMPTED_POSTS` (3) that nobody answered, no more until a
  person writes in one of their threads or mentions the app in the channel.
  Unanswered posts stop counting after 30 days.

A conversation a cloud Intern starts is registered as its thread, so replies
reach it without a mention. Replying in someone else's thread doesn't claim it.
A desktop Intern's posts go to its linked thread unless it names another.

Apply **0106_slack_intern_posts.sql** before deploying the server, which refuses
to enable Slack without it. Then release the runtime/base and desktop. Slack
limits `conversations.history` and `conversations.replies` strictly for some
apps outside its marketplace; a limited read fails that check-in without holding
back replies. Private channels use `conversations.members`, covered by
`groups:read`.

An Intern attaches images and documents to a post by passing their absolute
paths in `files`. The engine checks them (images and common documents, at most
25 MB each, ten per post), asks the server for Slack upload URLs
(`prepareFiles`, which calls `files.getUploadURLExternal`) and sends the bytes
from the computer straight to Slack. The post carries only sealed tickets, and
the server shares the files with `files.completeUploadExternal` in the same
channel or thread. File bytes never pass through the API or Postgres. This
needs the `files:write` scope: an install without it posts the text with a
note that an admin must reinstall Zuse in Slack (Settings shows Reconnect).
