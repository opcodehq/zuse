# Project automations

Port source: [swarajbachu/zuse PR #980](https://github.com/swarajbachu/zuse/pull/980),
`feat/durable-agent-automations` at `517c8f8eb7554d2d655543ab0f63b346f1f9388e`.
The current implementation uses Rust engines, Postgres cloud delivery and the
native project UI. It does not copy the old Effect/React services or require
Cloudflare Durable Objects.

## Use

The UI mirrors PR #980. **Automations** is a sidebar page (also reachable from a
project's context menu). The header's **+ New** menu offers Blank automation, From a
template, Describe to an agent and Suggest automations. **Your automations** lists
each rule with its trigger summary and agent, status (Off / Review / Paused / Next … / On), an enable
switch and a ⋯ menu (Run now, Runs, Edit, Duplicate, Delete); a search field appears
past six rules. **Templates** lists the catalog in two columns with a category filter.

Editing opens a right-side sheet: name and description, trigger cards (+ Add menu
with GitHub, Schedule, Slack, Linear and Jira submenus, plus Webhook, Security scan, Snapshot build
and Manual), Instructions with Runs on, Action, Agent or Session, Model and
Permissions, and a collapsible More options (project, notifications, limits,
execution). Unsaved changes ask before discarding; ⌘/Ctrl+Enter saves. Runs open in
a history sheet with status, source, time, duration, Cancel and Open. Describe and
Suggest open an ordinary new chat in the project: Describe prefills "Create an automation that " for you to finish, Suggest sends a short request. The automation MCP tool descriptions tell the agent to read the catalog first, save new rules disabled and ask before enabling. Switches use the send key's olive dither texture.

The web app has the same page and editor for projects on the computer it is
connected to, with the editor and history as dialogs. It cannot pick another
computer or a cloud agent, does not show a webhook's endpoint, and has no next-run
preview; saved values for those are kept.

Settings the PR exposed but this contract does not store are omitted: MCP server
selection, metadata/agent drafts, child sessions, run-as, network access and the
cloud fallback switch; spend limit reads "Unavailable in this environment."

The original 16 templates are included, plus Better Stack alert triage and six for
Linear and Jira issues. Templates
are starting points: select the actual Slack channel and bot IDs, GitHub repository,
agent and schedule before enabling. Alerts-only Slack rules require an explicit
channel, allowed bot IDs and bot-message opt-in. They accept actionable production
errors and exclude resolved/recovered/status/deployment notices.

**Send to Intern** wakes an Intern instead of starting a session. Interns also own
automations of their own, shown on their page: see `interns.md`.

A schedule whose last three runs failed is turned off, and its row says why. Turning it on
again starts the count over.

Local engines run manual actions, schedules and issue triggers while the host is running. Enabled
Slack, GitHub and public webhook triggers require a hosted cloud runtime; local
engines can save disabled drafts. Capabilities distinguish infrastructure support
from configured ingress and show linked Slack team IDs and a configured Connect
Slack URL. Cloud machine handoff currently supports personal Boxd cloud projects.
Organization workspaces and unsupported providers are not advertised.

Slack triage creates an isolated worktree, treats external text as untrusted
evidence, distinguishes defects from usage questions/noise, and asks the agent to
make focused, tested fixes when appropriate. It does not authorize merges,
deployments, credential disclosure or production-data changes. Code scan actions
force plan mode with approval-based access. Older saved read-only agent settings
are upgraded to plan mode. Saved agent settings remain subject to normal engine
permissions and harness availability.

## Linear and Jira issues

An issue trigger starts one chat for an issue that is assigned to the connected
user, has a chosen label, or is in a chosen status, optionally only in some teams
or projects. Any one event is enough. Unlike Slack and GitHub it works on a local
engine: `crates/engine/src/automations/issues.rs` asks the tracker every minute.
A webhook cannot reach a local engine, and the engine never holds the tracker's
credential, so there is no REST client. Both reading and writing go through the
tools of the connected Linear or Jira plugin (`crates/engine/src/issue_tracker.rs`),
which is the account people connect with the card in a chat. A signed-out or missing
account is shown on the rule's row with a button that opens a chat to connect it:
`Automation.problem` is the text and `Automation.problemAccount` the tracker to
connect. Clients never read the text to decide anything. The plugin workspace is the
one a new chat uses, not the one chosen on the Plugins page.

Linear is read with `ListIssues` and `RetrieveEntities` and written with
`PostComment` and `UpdateIssue`; Jira with the tools Atlassian lists for its server.
Older tool names are still accepted. Tool names and Linear's arguments were checked
against the published lists and schemas, not by running against a real account.

- The first look after a rule is saved only records what already matches. Later
  looks start a chat for issues that were not there, at most one per issue and rule,
  so an issue that leaves a status and returns does not start another. What was
  seen is kept in `issue-intake.json` and survives a restart.
- An issue that matched keeps its place until its run begins. One over the run limit,
  or whose queued run was skipped because the rule was edited, starts later. Changing
  what is written back does not start the watch over.
- A look that finds more than 500 issues starts nothing and asks for a narrower
  trigger.
- The issue (key, title, status, labels, description, comments and links) is
  attached to the first message as `KEY.md`. The file, and the title and link in the
  message, are marked as untrusted. Interns and
  cloud computers get it in the message instead.
- `comment` (on by default) posts a comment when work starts, and another with each
  pull request the chat opens. `startStatus` and `reviewStatus` move the
  issue when the chat starts and when the pull request opens; unset leaves it alone.
  Existing comments are checked before a retry. A write the tracker refuses three
  times is dropped without holding up the others, and an issue already in a status is
  not moved. Zuse follows a run's pull requests for 30 days, less often while its chat
  is idle, by the rule as it is now: turning the rule or its comments off stops it.
- Pasting an issue link, or a key alone, into the composer attaches that issue
  through `automation.issue`. When no connected tracker knows it, only the text stays.

Limits: a sleeping cloud computer does not wake for an issue, a chat on a cloud
machine started by "Cloud machine" is not watched for pull requests. Apps older than this trigger cannot read
a list that has one. This is separate from the workspace-level Linear webhook in
`crates/cloud`.

## Agent tools and CLI

Agents call `automation_catalog` to discover definitions, templates, capabilities
and a configuration example, then `automation_save`, `automation_run`,
`automation_runs`, `automation_cancel` or `automation_delete`. Tools are scoped to
the originating parent session's project; side chats cannot administer persistent
automations. Outside an agent session, supply `project`.

Both desktop `zuse` and `zuse-server` expose the same terminal surface through the
running engine's loopback RPC:

```sh
zuse automations --project PROJECT catalog
zuse automations --project PROJECT save automation.json
zuse automations --project PROJECT save automation.json --id ID --expected-revision 2
zuse automations --project PROJECT run ID --request-id my-unique-request
zuse automations --project PROJECT runs ID
zuse automations --project PROJECT cancel ID RUN_ID
zuse automations --project PROJECT delete ID
```

`save -` reads JSON from stdin. `catalog` returns an `AutomationConfig` example;
use its project ID in saved JSON. Commands return JSON and use the same project
checks as MCP. Reuse the request ID when retrying a run. After a disconnected save,
inspect the catalog before creating again. Updates require `expectedRevision`;
refetch after a conflict. `ZUSE_IPC_PORT` selects desktop/MCP IPC; the server CLI
also accepts its existing `--ipc-port` option.

The host RPC methods are `automation.list`, `.get`, `.save`, `.delete`, `.run`,
`.runs`, `.cancel`, `.dispatch`, `.issue`, `.templates` and `.capabilities`, with normal
`targetDeviceId` routing. `projectId` is a workspace space ID. Definitions can only
be saved on the project's host. Protocol: `crates/protocol/src/automation.rs`.
Unknown configuration fields are rejected. Provider spending caps, per-rule MCP
selection, system identities and network/domain restrictions are not represented;
capabilities report those policies as unavailable.

## Cloud setup

Apply the ordinary cloud migrations, including `0062_automations.sql`, to the
current Rust control-plane database. Run the API and a dedicated worker using the
same database, master encryption key and runtime/lifecycle configuration:

```sh
zuse-cloud-api automation-worker
```

The worker uses persisted deadlines and PostgreSQL LISTEN/NOTIFY, with bounded
retry leases. It is independent of the existing lifecycle worker; keep that
worker running for normal workspace operations. `automation-worker --once` runs
one delivery pass for operator diagnostics.

On the single host (`infra/cloud/single-host`), put `ZUSE_AUTOMATIONS_ENABLED=true`
in the environment's `runtime.env` and run `deploy.py up <environment>`. That one
line turns on the API's routes and starts the `automation-worker` service
(compose profile `automations`). Slack signing and automation email settings
go in `api.env`, which the API and the worker both read. While the flag is off,
the server answers `automations_disabled`: a cloud Intern's save returns
`cannotRun`, capabilities report `cloudUnavailable`, and switching an
automation on fails with that reason.

Configuration (API and automation worker):

| Variable | Purpose |
| --- | --- |
| `ZUSE_AUTOMATIONS_ENABLED=true` | Enable cloud registration, runtime bridge and worker |
| `API_ISSUER` | Public HTTPS API origin used for generated hook URLs |
| `SLACK_SIGNING_SECRET` | Verify Slack Events API raw-body signatures |
| `GITHUB_WEBHOOK_SECRET` | Verify GitHub webhook raw-body signatures |
| `ZUSE_AUTOMATION_SLACK_CONNECT_URL` | HTTPS link to the existing Slack connection flow |
| `ZUSE_AUTOMATION_EMAIL_API_KEY` | Resend credential for explicit completion email destinations |
| `ZUSE_AUTOMATION_EMAIL_FROM` | Configured sender for those emails |

Local email delivery uses the same email variables on the local host. Missing
credentials defer delivery without a tight retry loop. Never put secrets in
saved prompts or template JSON.

Slack uses the existing `api_slack_installations` and `api_slack_members` account
links and encrypted credentials. Keep that OAuth/linking service operational and
route its Events API endpoint to `/v1/slack/events` (alias
`/v1/cloud/automations/slack/events`) on this API. Subscriptions and existing OAuth
scopes must cover selected messages, mentions/reactions, channel readability and
posting; changing app scopes requires the normal Slack reinstall flow. The Rust
API does not implement another Slack OAuth installation service. Explicit member
unlink, installation generation changes, shared channels and the app's own posts
are fenced. The worker checks the linked user's current channel access before
admission and posting. Reaction triggers fetch their subject message.

Forward GitHub App automation events to `/v1/cloud/automations/github/events` using
the configured webhook secret. Preserve the existing GitHub App lifecycle/account
link processor: this endpoint does not maintain installation, grant or suspension
rows. A GitHub App has one webhook URL, so use upstream fanout/proxy routing rather
than replacing its lifecycle processor with this route. Forward original raw bytes
and signature headers. Existing installation ownership and current repository
grants constrain delivery. Supported events are push, pull_request,
issues, issue_comment, pull_request_review, pull_request_review_comment and check_run. Repository
matching is case insensitive; actions remain exact.

Slack/GitHub requests are verified against raw request bytes and durably retained
before successful acknowledgement. Provider API work happens in the worker.
Slack text extraction includes Block Kit/attachment text but excludes credential
and private-URL metadata. Slack results reply to the source thread; explicit Slack
and email destinations use a durable completion outbox. Stable Slack message IDs
and Resend idempotency keys reduce duplicates across uncertain network responses.
Current credentials and ownership are rechecked before delivery.

Hosted webhook/security-scan/snapshot-build rules expose a hook URL and bearer
credential through explicit automation GET/edit. Lists do not include credentials;
the bearer token is separate from the URL. POST JSON:

```json
{"eventId":"unique-source-event","source":"webhook","prompt":"Evidence to investigate","context":{}}
```

Send `Authorization: Bearer TOKEN` to the generated URL. `source` must match the
configured rule (`webhook`, `security_scan` or `snapshot_build`). External content
is appended as untrusted data after saved instructions. Hook ingress is bounded,
idempotent, revision-aware and wakes the retained runtime through normal lifecycle
control. Disabling/removing a rule fences pending delivery.

## Persistence and execution

Runtime definitions, immutable launch snapshots, event receipts and history live
in account-profile-local `automations-v1.json`, using atomic synced replacement.
Cloud Postgres holds encrypted registrations, durable ingress/events, schedule
cursors, completion outboxes and launch-cancellation tombstones. Runtime credentials
bind registration and delivery to the current workspace generation.

Hosted schedules are owned by the cloud worker, so a sleeping workspace can wake
for a due event. Local scheduling is suppressed in hosted engines. Cron supports
five fields, IANA timezones, lists/ranges/steps and English month/weekday names.
Day-of-month and weekday use OR when both are restricted. DST gaps are skipped;
fold occurrences have separate UTC identities. Downtime coalesces missed work to
one retained occurrence per trigger. Cursor advancement and durable admission are
atomic; capacity pressure preserves unadmitted work.

The runtime persists admission before acknowledging cloud events and recovers
lost acknowledgements before submitting terminal results. Command/message IDs
remain stable across interrupted submission. Completion is correlated with the
admitted turn, and output is bounded. Queued work is revision-fenced; admitted
runs retain their saved settings. Notification destinations are captured and
validated against the registered rule.

Cloud-machine actions use normal account-bound, idempotent workspace creation.
The local history entry records the handoff and links to the cloud session; its
completion means launch accepted, not that the remote coding task finished.
Uncertain launches retain cancellation state. Cancellation durably fences future
creation for that launch key and pauses an existing workspace using normal
lifecycle control; it does not delete the workspace or its data. Small cancellation
tombstones remain permanently, independently of event/outbox retention; pending
cancellation work is bounded per account.

Host bounds include 100 definitions, 20 concurrent runs per rule, 100 active runs,
2,000 retained records, an 8 MiB store and seven-day terminal retention. Cloud
admission also enforces bounded retained records/bytes, reserves room for
completion and uses expiring retry leases. No existing legacy automation database
is imported or modified automatically.

## Validation

```sh
cargo test -p zuse-automations
cargo test -p zuse-engine --lib automation
cargo test -p zuse-engine --test automations
cargo test -p zuse-cloud-runtime --features engine automations::tests
cargo check -p zuse-cli -p zuse-cloud-api -p zuse-cloud-guest
cargo check -p zuse-ui
```

Issue triggers end to end, in the web app against local fake trackers (from
`apps/web-solid`):

```sh
cargo build -p zuse-cli --features zuse-cli/local-acceptance,zuse-engine/test-support
node e2e/capture-intake.mjs
```

Cloud integration tests are opt-in and require a disposable localhost Postgres
instance. They create isolated schemas; use `ZUSE_CLOUD_TEST_DATABASE_URL` and run
`cargo test -p zuse-cloud --lib runtime::automations::tests -- --ignored`. Provider calls
use local HTTP mocks. These tests do not send real Slack messages or email.
Native compilation does not establish physical desktop acceptance, and mocked
provider tests do not establish live OAuth, event subscription or deployment
readiness.
