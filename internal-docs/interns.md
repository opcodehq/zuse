# Persistent Interns and application control

Interns coordinate ordinary conversations. A worker conversation keeps its own
environment, provider, model, checkout, history and nested agents. The Intern owns
its purpose, repository scope, instructions, decisions, digest and reports.

See [Private website forms](../docs/intern-websites.md) for private login, checkout and saved fields on the home desktop.

## Authority and storage

Each Intern has one home engine. Its private state is stored under that engine's
resolved profile in `interns/state.sqlite`; its coordinator checkout is a private
directory beside that database. Local profiles require no hosted account.

Profiles from before Zots were renamed Interns kept this state in `zots/`.
On first open the engine copies the database and control token into `interns/`,
leaving the originals in `zots/` so an older build still opens them, and
renames the `zot_*` tables and `zot` columns in the copy (`interns/migrate.rs`).
Interns created before the rename keep their coordinator folder under `zots/<id>`,
because harnesses key saved conversations by working directory. Engines keep
accepting the old method, field, tool and chat-id names (`interns::legacy`) for
one release.
Account profiles do not share this database with local profiles.

Commands require a caller-minted command ID. The input, result, state mutation,
file versions and delivery intents commit in one SQLite transaction. Reusing
an ID with different input fails. Retrying identical input returns the original
result, even when later commands changed the Intern. Revision and file-version
preconditions reject stale edits. Restoring a file creates a new version.

Unresolved decisions are structured records. Rewriting `DIGEST.md` never resolves
them. Instructions, worker rules, notes and digest are separate versioned files.
Files and decisions remain in private storage after deleting the coordinator;
worker conversations and repository files are preserved.

The coordinator runs in its private workspace and delegates repository edits. It delegates repository
writes through scoped Intern tools. Worker requests use the existing conversation
queue, isolated worktree creation and provider permissions. Model reports cannot
grant authority. Agent follow-ups always debit the configured automatic limit;
an agent cannot label a follow-up as human-authored to avoid that limit.

## Delivery and supervision

The Rust supervisor reconciles durable delivery intents, current session records
and completion markers. Pending dispatches respect the Intern concurrency limit.
Sending and unacknowledged execution reserve capacity until reconciled. Commands
enter the existing conversation queue with stable identities; the destination's
processed ledger prevents duplicate execution after acknowledgment loss.

Worker results, questions, failures and placement problems produce deduplicated
durable events. Events wake an idle coordinator once per event/conversation;
notifications remain available until explicitly acknowledged. Regular monitoring
does not invoke a model. Completed turns are reports, not proof that an objective
is complete. Stale or absent execution status is unknown.

Remote workers use authenticated paired-engine links. Their executing engine
owns a persistent membership claim and worker instructions. Claims reject a
second Intern home. Versioned release tombstones reject delayed old claims, and
home-side release intents retry after reconnect. Delivery waits for a successful
destination claim. Remote instructions refresh before new orchestrated delivery
and are applied by the worker host on subsequent turns.

Pause prevents new automatic dispatch. Stop cancels pending delivery and records
worker interruption intents. Archive also archives worker conversations. Fresh
coordinator conversations preserve worker membership, files and decisions and
retain links to previous coordinator history. Home transfer is outside this
version.

## Automations

An Intern owns automations: project automations (`automations.md`) whose
`projectId` is `intern:<id>` instead of a project, stored and scheduled by its
home engine. They need no repository and are removed with the Intern.
`InternAutomations` (`automation::InternAutomationAction`) lists, saves,
switches, runs and deletes them. Clients call it for the owner. The
`intern_automation` tool calls it through the control gate, which marks the
caller as the Intern itself:

- What an Intern creates is on at once: Interns run with full access, and the
  owner can turn it off on the Intern's page. An edit keeps it on or off as it
  was. An Intern can pause its own, never turn one on that is off. Older ones
  saved off with `needsApproval` keep waiting for the owner.
- On a cloud computer whose server hasn't accepted automations (still
  connecting, or `automations_disabled`), a new one is saved off and the save
  result carries `cannotRun` with the reason, which the Intern tells the owner.
- It can't change project automations that send to it. It can list them.

A run handed to an Intern stays Running until the coordinator turn that carries
its event ends, and records that turn's reply or error. Acknowledging the event
also finishes it. A run unfinished after 24 hours fails, unless the Intern was
paused meanwhile: then the run is done as delivered and the event waits for the
Intern. A handed-over run doesn't hold back the automation's next one, so a burst
of events can share a turn. Only an Intern's own schedule is skipped while its last
run is unfinished.

After three failed scheduled runs in a row the automation is turned off with
`pausedReason`, shown on its row, and an Intern gets one event saying so. This
applies to every scheduled automation, not only an Intern's.

### Check-ins

`onlyWhenNew` on a schedule makes it a check-in. Before waking the Intern the
engine reads its linked Slack channel and its open issues for changes since the
last look (24 hours for the first). What Zuse posted and what the Intern changed
itself don't count. With nothing new the run is Skipped without
a model call. Otherwise the event carries the changes as untrusted evidence. If
Slack can't be read the run fails instead of passing for quiet. A check-in's
reply is not mirrored into a linked Slack thread, so check-ins never share a turn
with other updates. Reading Slack happens beside the automation loop and doesn't
hold up other automations.

See `slack-app.md` for what an Intern can do in its channel.

## The lead

The lead is one Intern with the id `lead` and `Intern.lead` set
(`interns/lead.rs`, types in `crates/protocol/src/lead.rs`). A computer has at most
one. The engine makes it when the owner first sets its mode (`setMode`), on the
agent the owner used last unless the client names one. It can't be a cloud Intern,
whose computer has none of the owner's chats. Computers that can run one advertise
`lead-v1`, and clients offer the lead only there.

It is an opt-in experiment with its own switch, **Settings → Experimental → Lead**,
saved like the one for Interns. The lead needs both, so its switch turns Interns on,
and turning either off hides the lead everywhere. That first sets its mode to Off,
because a lead nobody can see must not keep answering; if the engine can't be told,
the switch stays on. Turning it back on sets Ask first, never Auto.

The phone apps have no switch of their own to save: theirs, also under Experimental,
is the lead's mode on the computer that is open, so off means Off there. They put
the lead above the chats instead of among the Interns, and hide the messages that
told it what stopped, which the cards already show. A lead started from a phone
stays hidden on a desktop whose switch is off.

It opens its chat with what it noticed about how the owner answers their agents.
The engine reads the owner's newest replies on this computer once for that
(`lead/habits.rs`), masks what looks like a secret and gives them to the lead's own
model. What the owner confirms goes into `USER.md`, like any Intern's.

The supervision pass finds the owner's own chats that stopped, without a model
call: idle or failed, on this computer, in one of the lead's projects (all, when it
has none). A chat gets three minutes for its owner to answer; chats that stopped
within the last day count, and others that stopped a minute ago join the same list.
It leaves out chats that are archived, snoozed, settled, in plan mode, a child of
another chat, part of any Intern, running subagents, waiting on a question or
approval, or touched by the owner since the stop. Plan mode is left out because a
delivered message always runs outside it. Each stop is one case, listed once, up to
10 to a `chatsStopped` event. The next list waits three minutes, and until the last
one reached the lead.

The lead has one command for a case, `answer`. The engine decides what comes of it:

| Mode | `answer` | `send` by the lead |
| --- | --- | --- |
| Off | Nothing new is listed | Only after the owner wrote to it about the card |
| Ask first | A card for the owner | The same |
| Auto | Sent at once. A card when it asks the owner, has pictures, or the chat got `maxFollowups` answers in a row since a person wrote there | The same |

`Intern.lead.cases` carries the open cards to clients, derived when the Intern is
reported. "The owner wrote" means a person wrote in the lead's chat after the card
was shown. The engine can't tell a yes from a no: that part is the agent's reading.
The owner's own `send` and `skip` are exact.

Pictures the chat's agent showed or looked at since a person last wrote are copied
to `uploads/lead/<case>/` when the chat is listed, so a card shows them as they were
and clients can read them. A card takes only pictures from that list.

An answer goes out through the outbox as an attributed message, never as the owner.
It is checked again as it leaves and dropped if the chat moved on; when it can't be
handed over, the card comes back with what was to be sent. What the owner did
with the cards, and answers that weren't sent, are told with the next list, so a
button never costs a turn. The lead can't change its mode, or delegate, adopt or
message threads, which would be a way around asking. Unlike other Interns it can't
change its name or look: the owner finds it, and what it sent, by those.

## Public control surface

`ControlInfo` reports the API version, operation catalog and canonical Intern command
schema. Rust generates the npm SDK's TypeScript contracts. The application UI,
SDK, CLI and MCP use the same engine operations. Provider model transports remain
separate from application control.

`zuse-control` links the RPC client and protocol, with the relay implementation
disabled. It never starts an engine. It supports `info`, `call`, `watch` and
`mcp`. `--discovery` selects `<profile>/interns/control.json`; the default searches
the local desktop/server profiles. Discovery files contain owner credentials and
must remain private. For cloud control, use an explicit discovery file and a
`wss://.../api/control` endpoint.

The cloud control endpoint forwards only authenticated `ControlCall` envelopes;
browser cookies and raw engine operation names grant no control access there.
Engine-injected agent credentials are bound to a live originating coordinator
and its Intern. Environment identity strings are attribution, not authorization.
The existing loopback RPC remains available for installed application clients.

Existing chat tools remain available for ordinary conversations. Coordinator
tool catalogs expose inspection plus scoped Intern operations, including versioned
file reads/writes, delegation and worker reports. The native harness receives
the same scoped context as subprocess providers.

## Installation and publishing

`scripts/package-control.mjs` produces a `control/` directory containing the
platform binary, npm tarball and version/checksum manifest. Include that directory
alongside the executable in native application and cloud runtime packages.
The Control artifacts workflow builds matching Linux and macOS artifacts and
can publish the npm package through the protected `npm` environment.

At startup, packaged applications verify the bundle and probe the binary version,
stage it in `~/.zuse/control/<version>`, and atomically replace the managed CLI
link. The previous binary installation remains available. Existing global npm
SDK installations update from the bundled tarball with lifecycle scripts disabled.
Project manifests and lockfiles are never edited. `ControlUpdateStatus` reports
failures; `RetryControlUpdate` retries them. Source builds without a bundle report
an unmanaged installation.

## Verification boundaries

Behavior tests cover receipts and restart, version conflicts, retained decisions,
membership exclusion, release tombstones, bounded follow-ups, cancellation,
profile separation, real isolated git worktree execution, and deduplicated reports.
SDK tests cover authentication envelopes, cancellation, connection failure without
replay, TLS requirements and bounded subscription buffers. Update tests cover
checksum failures, previous-version retention and unchanged project lockfiles.

Authenticated cloud/provider smoke tests, a full native UI walkthrough and actual
npm publication remain release gates. An isolated Rust UI type check cannot
replace the native WebKitGTK/browser build or desktop interaction acceptance.

## Issues and linked delivery

An Intern owns a durable issue backlog in its home profile. The Overview counts
what needs the person and how much is done, then lists the work under way, live
threads no open issue tells about, and automations. Work lists every issue
under its board status, with unanswered decisions under Needs you, a search and
a filter for what needs the person. The desktop pages are
`crates/viewport/src/intern_issues/panel.rs`; the browser's are in
`apps/web-solid/src/features/interns`. Both draw from the same small set of
parts (`intern_panel_parts.rs`, `panel-parts.tsx`) and the same progress count
(`presentation/intern_panel.rs`).

Issues have stable caller-minted IDs, sequential display numbers within their
Intern, title, description, status, priority, assignment, optional calendar due date,
labels and relations to other issues in that Intern. Assignment is to the owning
Intern; threads are linked work, not assignees. Issues are local application records,
not synchronized copies of an external issue tracker. The current surface does
not move issues between Intern homes.

The public `InternCommand` actions are:

- `createIssue` and `editIssue`: `issueId` and `details` (`title`, `description`,
  `status`, `priority`, `assigned`, `dueDate`, `labels`, `relations`).
- `linkIssueThread`: `issueId` and a `chatId` belonging to this Intern.
- `linkIssuePullRequest`: `issueId`, canonical HTTPS GitHub PR `url`, and `title`.
- `unlinkIssueThread` and `unlinkIssuePullRequest`: remove a link using its
  `chatId` or `url`; unlinking does not release or stop a worker.
- `commentIssue`: `issueId` and `text`.
- `delegate`: optional `issueId` alongside the existing worker, model and base.
  The issue must be assigned and open. Linking the new thread, moving the issue
  to `inProgress`, worker membership and durable delivery commit together.
- `setIdentity`: any of `name`, `mascot` and `color`; what the Intern itself uses
  to change who it is.

These use the same revision preconditions and command receipts as every other
Intern mutation. Replays preserve the original result and do not duplicate comments,
links, notifications or worker launches. Old stored Interns default to an empty
issue list. Issue activity survives engine restart.

Human assignment, edits, comments and PR links wake an active coordinator through
durable events. Coordinator-authored mutations do not wake themselves. Paused
Interns retain these events until resumed. Worker reports enter linked issue activity
once; failures, unavailable placement and input requests mark open issues blocked.
A settled worker turn never automatically marks an issue done. The coordinator
must inspect verification, link the PR when applicable, and explicitly advance
review/completion. Terminal issues are not reopened by delayed worker reports.

### Ownership and lifecycle

Every issue has at most one owner: the Intern, one of its threads, or the user
(`details.owner`). Issues saved before owners existed read `assigned: true` as
the Intern; `assigned` stays in step with the owner for older clients. Issues
also carry `doneCriteria`, `outOfScope` and an optional `parent` (one request
issue with a child per shippable change).

The engine keeps owner and status consistent. The user owning an open issue
means `needsYou`; anything else moving off `needsYou` returns to `inProgress`
when a thread is linked, else `todo`. `delegate` makes the new thread the owner.
`askUser` (`issueId`, `question`, optional `recommendation`) hands an issue to
the user with a question entry; a person's comment on a `needsYou` issue hands it
back to the newest linked thread still in the Intern, else to the Intern, and
wakes it. The coordinator closes work with `closeIssue` and a note explaining
the result. Use `completed` for a delivered outcome such as an SEO audit,
`merged` for a linked PR that merged, or `dropped` for canceled work.

Coordinator-created items start in backlog or todo. An Intern can work directly
on its own items. Existing completion criteria must be preserved. Moving to
`inReview` requires a linked PR and `needsYou` requires a question.
A thread report whose first lines say `Status: blocked` (or
`needs…`) marks the issue blocked and hands it back to the Intern.

The coordinator prompt lists closed issues as one line each. Pending events reach
an idle coordinator as one message per supervision pass, with each event's id
and a shared ~48 KB budget; `intern_events` keeps every report in full.

Local and paired workers receive their linked issue IDs in their host context.
Their live, engine-issued credentials allow only comments and PR links on issues
linked to their own thread. The Intern home rechecks membership and issue scope;
workers cannot edit assignment/status, create unrelated issues or close work.

Intern-delivered messages store a display envelope with the sender's name, avatar
and coordinator chat identity. Both clients render this above a left-aligned
message bubble. The envelope is display context, not a permission grant. Existing
chat-to-chat attribution remains supported. Model-free activity notices carry a
separate display flag and render as compact rows. Host instructions and linked
issue context stay outside the visible message body. Reports retain the final
assistant text, capped at 16,384 characters with an explicit truncation marker.
Coordinator activity uses its stable chat identity so renames and fresh
conversations retain readable authorship. Linked PR pages provide issue/thread
backlinks and keep their navigation inside the Intern inspector.

### Conversation and routed answers

The issue detail is one conversation shared by the Intern and its linked
threads. A **Threads N** control lists the coordinator and every linked thread,
marks the owner (the one accountable routing target), and opens each
conversation. Comments, worker reports and questions render as attributed cards
with replies nested one level deep; quiet events (status, owner, priority and
link changes) render as rows, and runs of three or more fold into one summary
line that never hides questions, blocked or needs-you changes. New updates store
typed `changes` (`field`, `before`, `after`, wire values); older entries keep
their text. Clients treat stored values as plain text. CI and merge events are
not persisted in Intern issue data, so the timeline does not show them.

A person's comment (owner-authenticated scope only; coordinator and worker
credentials always carry an actor) goes straight to one thread only when it
answers that thread explicitly:

- a reply to an entry the thread wrote (a report or a comment), or
- an answer to the open question on a `needsYou` issue when `askUser` recorded
  the live thread that held the issue (`thread`), the question is still the
  newest one, and the comment's `expectedRevision` is not older than the
  issue's details revision.

Anything else (ordinary comments, untied or stale answers, replies to the
Intern) wakes the coordinator as before; untied and stale answers record why in
`delivery.detail`. A routed comment enqueues one `messageWorker` outbox row
with id `<commentId>:answer` in the comment's transaction, so receipts and the
destination ledger make retries, double submits and restarts deliver it at most
once. It waits while the thread is busy (it never steers a running turn), while
the Intern is paused or a remote worker is offline, or for a free slot. Closed
issues, stopped or archived Interns, threads that left the Intern or the issue,
and threads the person stopped are never revived: the comment is kept with
`delivery.state = held` and a reason, and the same checks run again just
before dispatch (`cancelled`). An answer held from its thread hands the issue to
the Intern, never to that thread or another one. Answers without an
`expectedRevision` stay with the Intern and say a revision is required. The
coordinator's event shows the comment as plain text; the recipient lives in the
board's hidden `delivery` metadata, and the coordinator guide says not to relay
a delivered comment.

Each supervision pass holds the admission lock every command takes, so the
pre-dispatch check is the linearization point: a stop, release or close commits
either before it (the answer is cancelled) or after the message was queued
(the thread's turn is then interrupted like any other stop). A queued message
is not recalled.

`delivery.state` is `queued`, `retrying` (with the error), `sent` (the
thread's queue accepted it, which is not proof it was handled), `answered`,
`cancelled` or `held`. A report becomes the answer only by turn identity: the
transcript entry that started the settled turn ending at `lastCompletedTurn`
must be one of that thread's delivered `:answer` messages, so several queued
answers each match their own turn. If several delivered answers are
coalesced into one input turn, only the one that started it is linked; the
others stay `sent`. Delivery states are projected with a fixed
number of queries per Intern. The link is stored on the comment
(`delivery.reply`) before the report is recorded, is retried while the
transcript hasn't caught up, and is never replaced. Interrupted, failed and
input-request turns are not linked; their comment stays `sent`.

The line above the comment box shows the owner's (else the coordinator's)
confirmed run state: working only from a fresh session report, "can't confirm"
for a busy-looking chat without one, queued with its slot, needs input, or a
queued or retrying reply. Comment drafts stay until the engine confirms them.

Checks cover persistence/retry, stale revisions, atomic delegation/rollback,
link validation, scoped worker writes, legacy records and report deduplication.
The real-engine acceptance scenario uses a deterministic ACP coordinator and
worker, exercises isolated checkout and scoped writes, and verifies clean visible
kickoff text, hidden issue context, activity notices and explicit acceptance.
Browser and Linux native walkthroughs cover the issue surface, attributed
messages and linked PR navigation. The native verification build excludes the
unused WebKit helper; it does not verify WebKit integration or macOS rendering.

## Rules, notes and files

Each Intern keeps versioned text files in its home profile (`intern_files`).
Eight root files have a fixed meaning. People can edit and restore them, but
they can't be deleted, moved or replaced by a folder:

| File | Written by | Reaches |
| --- | --- | --- |
| `AGENTS.md` | People only; the engine refuses coordinator writes and restores | The coordinator's brief, as "The user's rules for you" |
| `INSTRUCTIONS.md` | The coordinator, and people through settings or Drive | The coordinator's brief, as its Purpose |
| `NOTES.md` | The coordinator and people | The coordinator's turn, after it changes |
| `WORKERS.md` | People only; the engine refuses coordinator writes and restores | Every worker prompt, unchanged |
| `DIGEST.md` | The coordinator | Nobody's prompt; the user reads it |
| `SOUL.md` | The coordinator and people | Identity in the coordinator brief |
| `USER.md` | The coordinator, automatic memory and people | Explicit preferences, refreshed when changed |
| `MEMORY.md` | The coordinator, automatic memory and people | Short index of knowledge and skill paths |

New Interns start with all eight plus empty `handoffs/` and `reports/`
folders. Interns created earlier keep their files exactly as they were. They
get no `AGENTS.md` or folders until someone creates them, and Drive shows the
missing reserved files as "not written" rows. Opening an older profile adds
the two new tables and changes no file.

**Who the Intern is.** An Intern may change its own name, mascot and colour
(`setIdentity`), its `SOUL.md` and its `INSTRUCTIONS.md` without asking. Every
version is kept, so the owner can put an earlier one back. `AGENTS.md` and
`WORKERS.md` are the limits the owner set, so the engine refuses to let the
coordinator write or restore them. `configure` stays with people too: it also carries the
model, access, repositories and the automatic limit. An uploaded picture is the
owner's; it keeps showing over a mascot the Intern picks, and the result of
`setIdentity` says so.

**Audiences.** The coordinator gets `AGENTS.md` and `INSTRUCTIONS.md` in its
brief. The brief rides again only when its hash changes, so an edit applies
from the next turn and a running turn is never altered. `NOTES.md` rides in
the first turn of a conversation and again whenever its version changes. It
is fenced in `<notes>`, with `&`, `<` and `>` written as entities so the
text can't close the block or open a new one, and labelled as information
that grants no permission. The fence is formatting, not an authorization
boundary: what the coordinator may do is decided by the engine's checks. A worker gets `WORKERS.md` exactly as the engine always delivered
it, plus its linked issues. It never gets `AGENTS.md`, `NOTES.md`,
`INSTRUCTIONS.md`, `DIGEST.md`, other files or coordinator history. Every
other file and folder stays out of every prompt; the coordinator sees only how
many there are and opens them with `intern_files`. Each turn reads its files
in one statement, so its brief, notes and file versions come from one
snapshot. That statement returns the reserved files' text and only the paths
of the rest, so large documents are never read while a turn is assembled. The
turn's ledger (`intern_coordinator_turns`) records the version of every
reserved file it saw, and turns report changes as "AGENTS.md changed
(version 3)".

**Size.** The brief carries at most 16 KiB of `AGENTS.md` and a turn at most
8 KiB of `NOTES.md`. A longer file is cut on a character boundary with a
line giving the bytes shown, the total and the `intern_files` read for the
rest. A missing or empty file adds no section. `WORKERS.md` is never cut.
Files are capped at 1 MiB, as before. For a worker on another device, the
worker's engine rejects a binding whose instructions, `WORKERS.md` plus the
linked-issue JSON, exceed 1 MiB. That existing bound surfaces as a pending
placement event and is unchanged here.

**Precedence.** The coordinator's hard rules and the engine's permission
checks come first, then `AGENTS.md`, then `INSTRUCTIONS.md`. `NOTES.md`,
thread reports and other files are information. Markdown can't widen scope,
grant a permission or change who may call a command.

**Two different AGENTS.md files.** The Intern's `AGENTS.md` is a row in the
Intern database. The engine puts it in the coordinator's brief, and it is
never written into a checkout or the coordinator's folder. A repository's
`AGENTS.md` is an ordinary file on disk that a worker's harness reads
natively from its worktree, as it always did. It governs that repository's
conventions, and `WORKERS.md` adds how to work for this Intern. "Only people
edit it" is a rule of the Intern file API (`writeFile` and `restoreFile`
from a coordinator credential are refused). It is not an operating-system
sandbox: anything with access to the profile database can change the row.
Separately, the coordinator's own harness may load an on-disk `AGENTS.md` or
`CLAUDE.md` from its private working folder if one is there; that is neither
the Intern's database `AGENTS.md` nor a repository's rules for workers.

**Reserved names are exact.** Only these eight ASCII root paths are reserved.
Drive lists them by role. A
look-alike name, such as `agents.md`, a Cyrillic `А` or the same name in a
folder, gets no role and is an ordinary document.

**Folders and paths.** A folder exists while a live file sits under it or
after someone creates it (`intern_folders`), so an empty folder stays until
it is deleted. Paths are relative and `/`-separated, at most 256 bytes. They
can't have empty, `.` or `..` segments, backslashes, control characters,
names with spaces around them, or the `guide/` prefix. A new file or folder
is refused where a file or folder already is, or under a path that is a file.
Paths saved before these rules stay editable.

**Operations.** `deleteFile`, `moveFile`, `createFolder`, `moveFolder` and
`deleteFolder` are ordinary Intern commands with receipts, so the same
authentication and revision rules apply as for every other action; workers
can't call them. Deleting writes a new empty version and records it in
`intern_file_deletions`. History keeps every version, and restoring an
earlier one brings the file back. Restoring a deletion itself is refused, as
is restoring into a path a folder now holds. A move deletes the source and
writes the destination, so history stays with the old path. `moveFolder` and
`deleteFolder` must name every live file under the folder at the version the
caller saw. The engine refuses the whole command if a file was added, edited
or removed since, so nothing a client didn't show is swept up. Each command
runs in one transaction.

**Compatibility.** `intern_files` keeps its columns, so an older engine
opening the same database can still read and write it. That is schema
compatibility only. Older engines don't know about deletions or folders, so
their writes aren't guarded the way this version's are:
- They show a deleted file as an empty one, and saving it brings it back.
- They can write a file at a path that is also a folder.

This version doesn't hide such a collision: Drive shows both the folder and
the file. Moving or deleting that file acts on the file alone: the folder, its
children and their history stay as they are.

When a version was saved is kept beside `intern_files`, in `intern_file_times`,
so an older engine still writes the four columns it knows. What it writes, and
every file saved before dates were kept, has none. A move keeps the date.
Listings come newest saved first, and `InternFile.updatedAt` is optional.

`Intern.folders` and `InternFile.deleted` are additive and optional on the
wire. Older clients ignore them: they list current files as before, and a
history shows a deletion as an empty version.

**Clients.** Native and browser Drive open with what the Intern is and keeps:
its identity in its own colour, then a card for every other reserved file with
its role and how it begins (`document_preview`). Below are the four files saved
last, then a tile for each folder with how many files it holds, then the files
that are in no folder. A folder opens as its own page, its folders on top and
its files newest first under Today, This week and Earlier, 50 at a time. Files
show their own title (`document_title`); a file's page and search know its path
too. The panel keeps each Intern's open folder, and one that was deleted or
moved leaves the person in the nearest folder still there.

New files and folders start in the open folder, and Drive opens where they went.
Both clients delete only after a confirmation that lists everything the delete
removes. Reserved files offer no move or delete.

From the keyboard, Tab, Up and Down walk the files and folders, Enter opens one,
Left goes up a folder, F2 renames or moves and Delete deletes, each through its
dialog. A failed save keeps the draft. On a version conflict the
editor rebases onto the current version and says that saving replaces it; the
browser also shows the latest text beside the draft.

## Desktop coordination and memory

Creating an Intern on desktop starts its agent. The engine queues one coordinator
turn (`interns/introduction.rs`) with a short opening guide and what is already
known: the owner's name, the linked projects, the names and purposes of the
owner's other Interns, and excerpts of their `USER.md`. Nothing else crosses
between Interns. The agent greets the owner and asks its first question with the
harness question tool, which renders as tappable choices. The message that
starts the turn stays out of the desktop transcript. A retried creation reuses
the saved text and command ID. The Intern writes the agreed responsibility to
`INSTRUCTIONS.md`.

Start with the outcome. For “improve Interns” without a target, find out which
problem the owner wants solved. A research question can end in chat. A precise
request to compare two pages can proceed directly. None of these requires a
ticket, a worker, or a pull request.

The brief lists the linked projects with their folder on this computer, or says
that a project lives on another computer and needs a thread. The coordinator
reads those folders itself before it asks, and sends edits to a thread. Codex
and Claude Code can open them by full path. The native harness keeps its file
tools inside the Intern's own workspace, so there it needs a thread or shell.

Interns and their threads run on Approve for me. Claude Code and Codex apply
their own automatic reviewer. For an agent without one, the engine approves
routine work in these chats (`interns/autonomy.rs`) and records it in the
permission audit. It still asks before publishing, merging, deploying, pushing
to a shared branch, deleting outside the working folder, acting as root,
touching credentials, calling external MCP tools, or changing the Intern itself.
Command recognition is a courtesy stop, not a sandbox. Choosing Ask first for
the chat restores every prompt.

Every owner message gets a durable `ownerRequest`. After answering, acknowledge
it with `intern_acknowledge`. For multiple agreed outcomes, call `trackWork` with
the open request ID and 1–100 distinct titles. The engine saves the items and
acknowledgement in one transaction. Each item references its source. Recover
full text with `intern_events` and `history: true`. After a lost response, retry
the same command ID. The desktop Work view uses existing issue records and
preserves links, comments and history.

Delegate independent investigations, work requiring a checkout, or an
independent review when it helps. Reuse a thread for related follow-ups.
The engine applies concurrency and follow-up limits. Check the evidence in
worker reports before marking work complete.

Use `recordDecision` with a stable key, scope, decision, rationale and
`expectedVersion`. Supply the owner request ID when citing owner direction.
A reversal updates the same `decisions/<key>.md` with a version check. History
retains the old reasoning. Search via `intern_files` with `query`. The local
FTS5 index tracks live Markdown versions and returns up to eight excerpts.
Search hits cannot change role or permissions. Store verified procedures in
`skills/<name>/SKILL.md` and link their triggers from `MEMORY.md`.

Three parts of memory work without the Intern choosing to use them:

- **Saving** (`interns/capture.rs`). When the conversation has been quiet for
  90 seconds, one tool-less request reads the owner's new messages and returns
  lasting facts. It goes to the provider the Intern already uses: the cheapest
  model on Claude Code and Codex, the Intern's own model on the built-in
  harness, and not at all on other agents. Replies, worker reports and files are never
  sent. Each fact must quote the owner and carry no credential. Facts become
  dated lines in `USER.md` (about the owner) or `MEMORY.md` (about the work).
  Only lines written this way are ever replaced, or moved to
  `memory/archive.md` once a file passes 4 KB. "Automatic memory" under
  Advanced turns it off (`autoMemory`, on by default).
- **Recall** (`Interns::recall`). An owner message brings along up to three
  excerpts of notes that share at least two meaningful words with it. Each
  version of a note is sent once per conversation. Drive-backed notes use the
  index as it stands and refresh it behind the turn.
- **After a summary.** An agent that summarizes its conversation may drop what
  it was sent. A clear fall in the reported context size marks the chat, and
  its next turn repeats `USER.md`, `MEMORY.md`, `NOTES.md` and, where the brief
  is not a system prompt, the brief.

The built-in harness also summarizes ahead: once an Intern's reply is out and
its conversation is past three quarters of the compaction limit, it writes the
summary in the background. A message that arrives meanwhile starts at once.

Under Advanced, weekly memory review queues one event per UTC week when the
Intern is active and idle. Enabling it can trigger the current week's review
immediately. It uses model credits. Collaborators must be enabled on both
Interns on the same home device. Use `intern_files` with `peer` for shared
Markdown, or `consult` before acknowledging the request for one question and
one reply per peer. A reply cannot trigger another consultation. Both features
default off.

The chat shows a reply's first three progress messages. Later short ones fold
into one row that opens; long ones and the last message always stay.

Enter in an Intern's chat reaches it mid-turn, at its next step, whatever the
"Direct steer" setting says; Alt+Enter queues instead. Agents that cannot take
a message mid-turn, and messages with attachments, wait for the turn to end.
Slack requests always queue, so one person never redirects another's reply.

## Cloud Intern files

On a cloud computer whose server offers Drive (`internFilesOnDrive` in the
runtime bootstrap), the guest installs `DriveFiles` and the Intern store keeps
files on the scope Drive under `/interns/<id>/` instead of SQLite
(`crates/engine/src/interns/remote_files.rs`). File actions, lists, reads and
the per-turn read of the Intern's own files go through
`runtime/interns/{id}/files`. Each change carries an id derived from the
command, so a retried command never applies a change twice. The Intern's own
files can be edited and restored but not moved or deleted, as locally.

At start the guest moves files kept on the computer to the Drive (the current
version of each live file and every folder) under the admission lock, then
switches; a failed move leaves everything local and retries. Older local
versions are not carried over. History reads open the newest 10 versions of
each file. A deleted file can't be restored on a cloud Intern yet. Read-only copies (`CloudInterns`) include small current file previews from Drive.
Drive remains authoritative; history reads connect to the owning computer.

## Cloud Intern threads

On a cloud computer whose server supports it (`internThreads` in the runtime
bootstrap), each worker thread runs on its own cloud computer
(`crates/engine/src/interns/remote_threads.rs`). Delegate creates the thread
through cloud orchestration from the computer's own conversation, so it
inherits the project, agent and access; message and stop go to that computer.
The mapping from worker chat to thread computer lives in
`intern_remote_threads`. A cloud computer holds Intern deliveries until it
has said where threads run (`set_remote_threads` or `keep_threads_here`).
Cloud worker launch and follow-up messages carry the current `WORKERS.md` rules
and linked issue briefs from the coordinator's Drive-backed store. Their final
reply is reported to the coordinator, which updates the issues.

The thread is linked to the Intern at creation (`zuse_rust_intern_threads`).
When one of its turns ends or waits for input, the server queues a report
(`zuse_rust_intern_thread_reports`) and a sweep posts it into the coordinator
chat as a message attributed to the worker. Posting is ordinary command
admission, so it wakes the coordinator's computer. The coordinator turn records
the report as the worker's event, reads the worker's latest reply from its
computer, and shows it with the event id to acknowledge.

Holds, follow-up limits and routed comments that rely on watching a local
thread's session apply only partly to threads on their own computers.

## External MCP connections

A running computer exposes its conversation tools at `/mcp` on its browser
listener. `/mcp/connect` shows the connection URL and revokes connected apps.
Remote listeners require the configured HTTPS public origin. Loopback HTTP is
supported for local clients. This endpoint does not add a public tunnel.

External apps use OAuth authorization code with PKCE S256. Registration is
available through the advertised authorization metadata. The person approves
access in a browser signed in through this computer's private owner link, selects
projects on this computer or the account's other computers, and separately
enables execution if needed. Read-only
access is the default. Authorization codes are single-use and bound to the
client, exact redirect, resource and verifier. Connections expire after 30 days
and require a fresh sign-in; refresh tokens are not issued.

The engine stores connection grants and hashed bearer tokens in
`mcp-connections.sqlite` under its profile. Each call checks the grant before
resolving or routing operations. Discovery and transcript watches are scoped to
the selected projects. Revocation closes their active watches and rejects
subsequent calls; it does not undo accepted work or stop an agent already running.
Existing owner and coordinator control credentials keep their existing behavior.

Execution grants permit creating, messaging and stopping conversations, using
normal approval settings. They do not permit full access, automatic approval,
permission answers, terminals, arbitrary filesystem access, account changes or
calls to a computer that holds none of the selected projects. Conversations started or messaged through an
external connection pass its project restrictions into their agent's built-in
Zuse tools, including delegated conversations. A follow-up into an existing
stronger or unscoped active run is rejected. These restrictions govern Zuse
operations; the agent provider's sandbox still governs its shell and file tools.

The HTTP adapter shares the existing tool dispatcher. It uses JSON responses and
returns 405 for an optional GET event stream. Concurrent requests and cancellation
are supported, and one connection retains its send/wait correlation. Neither an
HTTP disconnect nor an uncertain engine reply automatically repeats a mutation.
After an uncertain send, inspect the conversation before retrying. The stdio
`zuse mcp` command remains available.

Owner automation can inspect and revoke connections through the control client:

```sh
zuse-control call ManageMcpConnections '{"action":"list"}'
zuse-control call ManageMcpConnections '{"action":"revoke","id":"connection-id"}'
```

A bound conversation retains its execution limits for later queued work and
restarts. After revoking access, the owner can release a stopped conversation for
normal use. Release refuses conversations with pending commands or messages:

```sh
zuse-control call ManageMcpConnections '{"action":"release","chatId":"conversation-id"}'
```


## The account's other computers

A grant is one set of project IDs. Each project's own `deviceId` (synced with
the account, fixed at creation) names the computer that serves it, so a grant
needs no per-computer section. Another computer is offered on the approval page
(`ManageMcpConnections` `choices`) and reachable only while this engine has the
account route (`LinkCache`) and that computer's device row advertises
`mcp-delegation-v1`. The existing tools address it as they already do: a
`targetDeviceId`, a chat's host, or `createChat`'s `deviceId`.

`Scoped` resolves the computer for every call. Calls for this computer pass its
checks as before. A call for another computer is sent there as
`DelegatedMcpRequest`, carrying the call and the grant narrowed to that
computer's projects. The destination keeps a derived grant
(`delegated:<grant id>`) and runs the call through its own `Scoped`, so the
project, folder, approval and running-work checks happen where the work runs,
and chats it starts there are bound to the derived grant. Their agents therefore
get the same restricted tools as agents on the entry point. Creating a chat there
waits up to five seconds for its row to sync, so follow-up tools can find it. A
derived grant cannot delegate again, and the destination refuses a `DelegatedMcpRequest` that
names another computer. The method is guest-blocked and absent from the control
method list; it only ever narrows what an account-route caller could already do.

Revoking a grant records a pending revocation for every other computer that
holds one of its projects, whether or not it is reachable, deletes the grant,
then delivers the revocations. A computer that does not answer gets them when
its heartbeats return and before any later delegated call to it.
The destination keeps a tombstone, so a call already in flight cannot recreate
the derived grant. Revocation does not undo accepted work.

Paired computers that only the desktop app connects to, and cloud computers, are
not reachable through an external connection yet: this engine holds no route to
them.

## Desktop cloud creation

Enable **Settings → Experimental → Interns**, then use **New Intern → Runs on →
Cloud** and choose a configured Cloud project. A connected Cloud agent is required.
The account engine creates a default-size computer with `purpose: "intern"`, then
creates the Intern on that computer's engine. Stable computer and command IDs
repair interrupted launches without creating another coordinator. Existing local
Interns stay on their original computer.

The desktop merges `CloudInterns` snapshots into its existing Interns list every
15 seconds without waking computers. The inspector labels these as saved
snapshots. Commands connect to the Intern's own computer; conversation sends use
the existing Cloud queue and wake policy. Snapshot worker locations open each
thread's actual computer and session, rather than the logical worker chat ID.
History reads explicitly connect to the computer. Files over the snapshot preview
limit require the live history view. The hosted web creation flow is unchanged.

These paths need the desktop build, a cloud guest release containing cloud
initialization, Drive previews and worker locations, and a cloud server build
containing the extended snapshot protocol. Older servers deserialize and then
serialize snapshots without the new worker-location field. No new database
migration is required. Cloud stays subject to its existing kill switches (`ZUSE_CLOUD=0` and
`ZUSE_CLOUD_BETA=0`); neither needs enabling in a normal native build. Interns
remain off until the user opts in.

Cloud Interns can bind a Slack channel from the Intern menu's Slack control.
The submenu shows the channel and provides Unlink. The install and Intern must
belong to the same workspace; teammates connect their own Slack accounts.
Mention Zuse to start, then reply in that thread. Requests wake the coordinator
through the server queue, and coordinator/worker-report replies return under
the Intern's name and mascot with every desktop closed. Changing a channel
requires unlinking first. Existing Slack task threads keep their task identity;
start a new thread for the Intern. See `slack-app.md` for release requirements.
