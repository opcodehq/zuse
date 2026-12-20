# Interns in the cloud

Status: plan, 2026-12-08. Based on main at `c263b22d`. Nothing here is deployed.

| Step | State on this branch |
| --- | --- |
| 0. Cut memory code | Done. `requests.rs` is 196 lines with tests; no new commands or tables |
| 1. Coordinator behavior | Done in the local engine: guides, brief rules, thread handoff through `linkIssueThread`. No hard limits: thread count and brief length are judgement calls in the guides |
| 2. Drive + sharing | Built: migration `0091_drive.sql`, `crates/cloud/src/drive.rs`, `/v1/drive/*` routes, upload sweep, the same sharing check as chats (`Access::workspace_permission`). Cloud Intern files live on Drive under `/interns/<id>/` (`0093_intern_drive.sql`, `runtime/intern_files.rs`, engine `interns/remote_files.rs`, guest `DriveFiles`); existing files move there once at start. Not built: chat attachments on Drive, scope purge on deletion |
| 3. Machines | Decided: the coordinator gets its own default-size computer that sleeps between turns, and each thread gets its own default-size computer that sleeps when its turn ends. Built: guest progress fix for computer-started turns, activity beat, Intern chats in the computer thread, guest session registration, read-only copies (`0092_intern_snapshots.sql`, `CloudInterns`), `purpose: "intern"` marker, threads on their own computers (`0094_intern_threads.sql`, `runtime/intern_threads.rs`, engine `interns/remote_threads.rs`, guest `OrchestrationThreads`) with a server report that wakes the coordinator |
| 4, 5 | Not started |

## What we are building

1. One Drive per workspace on R2. Intern files, issue attachments and cloud chat
   uploads all use it. PostgreSQL holds metadata and permissions. R2 holds bytes.
2. Intern state moves from the home device's SQLite into PostgreSQL. Issues get
   real tables. The Intern keeps working when every laptop is closed.
3. Machines follow one rule set. An Intern wakes only for its own events, and a
   worker gets its own machine only when it writes code in parallel with another.
4. The coordinator plans less and delegates outcomes. It groups related work
   into one thread and opens fewer issues and fewer threads.

"Workspace" means the tenant scope from the `X-Zuse-Workspace` header: `personal`
or `organization:<id>` (`crates/cloud/src/access.rs:9-38`). The database table
`api_cloud_workspaces` is one cloud computer for one chat thread. That name
collision is a source of bugs. This plan says "scope" for the tenant and
"computer" for the machine.

## Step 0. Cut the branch's memory code first

This review applies `thermo-nuclear-code-quality-review` to the uncommitted
work on this branch.

| Problem | Evidence | Fix |
| --- | --- | --- |
| A new 1,281-line file | `crates/engine/src/interns/memory.rs` | Target under 300 lines |
| Requirement plans duplicate issues | `PlanRequest`, `ResolveRequest`, `InternRequirement`, per-requirement `supersededBy`, chain walking in `current_scope_link` | Delete them. Issues already track work. A correction edits the issue, as `guide/lifecycle.md` already says |
| A second acknowledgement system | Requests have open, resolved and superseded states next to `intern_events` with acknowledge | Make an owner message an Intern event. The coordinator acknowledges it after it answers, or after it creates or links an issue. The existing event code carries it |
| Virtual files parsed from path strings | `guide/requests-after/<n>.json`, `guide/request-versions/<id>/<v>.json` | Delete them. List unacknowledged requests with `intern_events`. Read one original by event id |
| A checkpoint that can be rebuilt from state | `intern_memory_checkpoints`, checkpoint history, object GC | Delete them. The turn anchor is rebuilt from state on every turn |
| Capture hooked in three places | `doc_host.rs` queue, two paths in `sessions.rs` | One hook at command admission, next to `ChatRuntime::admit` |
| A weakened test | `migrate.rs` dropped the table-count assertion | Restore it and list the new table |
| The memory guide micromanages the coordinator | `guide/memory.md` makes it do request bookkeeping every turn | Delete it. One line in the brief: "acknowledge an owner request only after you answer it or link it to an issue" |

Keep three things:

- Immutable capture of the original owner message.
- The bounded "current work" anchor in each turn.
- The shorter brief wording.

The original text goes through the Drive blob port from step 2: a local
directory today, R2 in the cloud.

## Step 1. Coordinator behavior: fewer issues, fewer threads, no micromanaging

This step ships first. It is a prompt and policy change in the local engine, and
it improves every Intern before any cloud work lands.

### What causes the explosion today

- `guide/issues.md` says: "A request with several separately shippable changes
  gets one parent issue for the request and one child issue per change." A
  feature becomes five issues.
- `guide/lifecycle.md` says: "Create the issue and start its thread in the same
  turn." Every issue gets its own thread.
- `guide/commands.md` gives the parallel rule only in a delegate field note.
  Nothing tells the coordinator to put related work in one thread.
- The default `maxConcurrentWorkers` is 4 (`interns.rs:1956`,
  `apps/web-solid/src/features/interns/Config.tsx:57`).
- Briefs have no length limit. `worker.objective` takes any string.

### New rules

- **The unit of work is an outcome.** An outcome is something the user can check:
  a feature, a fix, a migration. One outcome gets one issue and one thread.
  Steps inside it go in that issue's done criteria, not in child issues.
- **Group by code, not by step.** Related changes go to one thread, which works
  through them in order on one branch. Split an outcome only when the parts touch
  separate areas of code and each part can merge alone. When unsure, use one
  thread.
- **Split discovery by layer.** The coordinator reads enough to decide scope and
  grouping: which repository, which area, one outcome or several. The worker
  finds the files, reads the code and picks the approach. The coordinator writes
  no file-level plans. The coordinator still does the triage itself.
- **Briefs have four parts.**
  - Goal: the outcome and the reason for it.
  - Constraints: rules the user or repository actually set.
  - Done: how to check the result.
  - Links: the issue and any evidence.

  Standing rules live once in `WORKERS.md`.
- **Reuse threads.** A follow-up or the next step in the same area goes to the
  thread that did the earlier work. That thread already has the branch, the
  context and a warm machine. A new thread is for a new area.
- **No hard limits.** How many threads to start and how long a brief is are the
  Intern's judgement, steered by the guides. Some work genuinely needs many
  threads. New Interns default to the engine's maximum (`maxConcurrentWorkers:
  32`), so the setting never decides for them; a user can still set a lower one.

### Files

- `crates/engine/src/interns/guide.rs`: rewrite `ISSUES` and `LIFECYCLE`, delete
  `MEMORY`.
- `crates/engine/src/interns.rs`: update the brief's hard rules and the default
  config.
- `apps/web-solid/src/features/interns/Config.tsx` and
  `crates/ui/src/shell/intern_forms.rs`: default to the maximum.

### How we check it

A fixed set of 10 requests runs against a mock repository. Each one is a feature
with 3 to 6 related changes, or a pair of unrelated fixes. Record issues created,
threads started, brief bytes, and whether the work finished. Pass when related
changes produce one issue and one thread, unrelated fixes produce two, and the
median brief is under 1.5 KB. Run the set before and after the change.

## Step 2. One Drive per workspace on R2

### Why one bucket with a prefix per scope, not a bucket per workspace

Clients never hold R2 credentials. The server signs every link for one object
and one request (`crates/cloud/src/objects.rs:36-53`). The server's permission
check is what isolates one scope from another, not the bucket. A bucket per
scope multiplies provisioning, credentials, CORS and lifecycle rules, and adds a
failure mode at signup. A bucket per scope becomes worth it only if a customer
needs their own keys or region. That is a later bring-your-own-bucket feature.

### Layout

R2 keys are opaque, immutable and encrypted:

```
drive/<scope digest>/objects/<object id>
```

The folder tree lives in PostgreSQL, not in key names:

```
/                          scope root
/users/<account>/          private to that member
/interns/<intern id>/      AGENTS.md, NOTES.md, DIGEST.md, WORKERS.md,
                           INSTRUCTIONS.md, reports/, handoffs/, requests/
/chats/<chat id>/uploads/  chat attachments
```

Each Intern gets one folder. Its sub-folders take the place of the separate
Captain buckets suggested earlier. Moving or renaming a file changes one row and
never copies bytes.

### Tables

- `drive_items(scope, id, parent_id, name, kind, created_by, sharing, current_version, retention, deleted_at)`
- `drive_versions(item_id, version, object_key, size, sha256, sealed_key, created_by, created_at)`
- `drive_uploads(id, scope, item_id, expected_size, expires_at)` for uploads
  that are not yet committed.

A write runs in this order:

1. The server signs a PUT link.
2. The client seals the file with a per-file key and uploads it.
3. A commit checks size and hash.
4. The commit inserts the version and moves `current_version` in one transaction.

A version that is never committed stays invisible. A sweep deletes it after
`expires_at`.

### Chat uploads use the same path

Chat attachments already do most of this:

- signed part uploads (`crates/engine/src/cloud/task_commands/assets.rs`)
- per-file AES-GCM keys (`crates/protocol/src/cloud_assets.rs:219-260`)
- metadata in `zuse_rust_launch_assets` with holds and release
  (`assets/release.rs`)

Today an attachment is transport only. The server deletes it once the computer
has it, or after 7 days. Generalize it this way:

- An attachment becomes a Drive item under `/chats/<chat>/uploads/`.
- A `retention` column with values `transient` and `kept` decides its life.
- `transient` keeps today's release rule. `kept` stays until someone deletes it.
- The current asset tables migrate into `drive_*`. One upload flow and one
  sweeper serve both features.

`purge_prefix` today accepts only `workspaces/<id>/` (`objects.rs:435-446`).
Widen the check to `drive/<scope digest>/`. Project cache retirement has the
same problem (`project_caches/source/retirement.rs:33-38`) and gets fixed in the
same change.

### Permissions

The cloud has no ACL tables today. The one sharing model is the JSON policy on
each chat, checked in `access.rs:113-186`: private or organization audience,
view or edit, and per-member grants. Turn it into a shared typed
`SharingPolicy` module with one check function. Then chats, Drive items and
Interns use the same code.

- A new top-level item is private to its creator. Children inherit their folder’s sharing policy.
- An item inherits sharing from its folder unless it sets its own.
- An Intern's folder, issues and attachments follow the Intern's policy.
- The coordinator and workers get grants scoped to one Intern's folder. The
  grant expires with the Intern's authority epoch (step 3).
- In a personal scope the only member is the owner, so the result never changes.
- The organization admin rule stays as it is today. Admins can open everything.
  This is a decision for you (see "Decisions").

Teams come later. This model already covers them because grants name membership
IDs, and teams add a new grant target.

### Issues

Issues today are a JSON array inside `interns.state` (`interns.rs:1110`). Move
them into tables:

- `intern_issues`, with one row per issue and indexed by status and owner.
- `intern_issue_activity`, an append-only log of comments and changes.
- `intern_issue_links`, connecting each issue to threads, pull requests and
  Drive items.

An issue attachment is a Drive item ID. Issues follow the Intern's sharing
policy.

## Step 3. Machines: when they start, wake and sleep

### What the code does today

- One cloud chat thread is one computer. `api_cloud_workspaces` has unique
  indexes on `chat_id` and on the provider sandbox
  (`crates/cloud/migrations/0000_application.sql:875-879`). Side chats in the
  same thread share the computer.
- **Most extra machines come from cloud agents, not from Interns.** The
  `cloud_agent` tool's `create_thread` starts a fresh cloud computer
  (`crates/protocol/src/cloud_orchestration.rs:27`). Its batch tool runs up to 32
  requests at once (`crates/mcp/src/cloud_agent.rs:40`). No account-wide machine
  cap exists; creation checks only entitlement and credits
  (`crates/cloud/src/runtime/creation.rs:446-471`).
- Intern delegation never creates a computer. A worker is a git worktree on the
  device that hosts its project (`crates/engine/src/interns/supervision.rs:701-725`).
- **Waking one computer does not wake other computers.** It does reconcile every
  Intern homed on that computer. The engine opens all Interns in its profile and
  starts one supervisor (`crates/engine/src/lib.rs:368,674`). Each pass walks every
  Intern. It starts a coordinator turn for any Intern with unread events and sends
  every pending delegate (`supervision.rs:240-760`). Unrelated Interns on the
  same machine can start model turns on wake.
- **Risk to confirm with a test.** This comes from reading the code. Intern turns
  start through `ChatRuntime::deliver`
  (`crates/engine/src/chat_runtime/delivery.rs:88`) and never get a row in the
  server's command table. Only that table and flagged gateway calls count as
  activity (`crates/cloud/src/runtime/lifecycle/idle.rs:49`). The idle sweeper
  could pause a computer during an Intern turn.

### Rules for the cloud version

1. **The server owns Intern supervision.** The model-free reconcile loop moves out
   of the engine and into the cloud worker service. It runs against PostgreSQL. A
   hosted engine starts with Intern supervision off, so a woken computer never
   starts turns for other Interns.
2. **A wake targets one chat.** An event for Intern A admits one command for A's
   coordinator chat. That wakes A's coordinator computer and no other machine.
   Workers wake only when someone sends them a message.
3. **The coordinator gets one small computer, and its workers share it by
   default.** Workers run as worktrees on the coordinator's computer, as they do
   locally today. A worker moves to its own computer only when the
   coordinator runs two writing threads in parallel on separate code. This keeps
   the common case, one outcome at a time, at one machine per Intern.
4. **Every Intern turn goes through the server's command table.** Turns then count
   as activity, show progress and survive restarts. This closes the idle risk.
5. **Machine use is behavioral, not capped.** There is no awake-machine budget
   and no cap on `create_thread`. Its tool description says each call is a new
   machine and points related work to `create_session` on the same computer.
   The existing billing allowance and monthly cap still apply.
6. **Machines start from the existing image chain.** That means a certified base,
   or an exact prepared-project cache when one matches. Ordinary wake resumes the
   retained disk. None of this changes.
7. **Idle sleep keeps its current shape.** Start with the 10-minute default
   (`crates/cloud/src/runtime.rs:91-96`). Measure coordinator churn before
   shortening it for coordinator computers.

## Step 4. Cloud Intern authority

- PostgreSQL holds Intern config, issues, events, the outbox and receipts. One
  transaction covers each command.
- Files live in the Intern's Drive folder (step 2).
- The cloud worker service runs supervision under a lease with an authority
  epoch. Every delivery carries the epoch, and the guest rejects stale epochs.
- Desktop, web, SDK and MCP use the same `InternCommand` contract. Routing goes by
  authority: local SQLite or cloud.
- Reads never wake a computer.

## Step 5. Move existing local Interns

Only settled Interns move: no running workers. The order:

1. Freeze the local Intern.
2. Export a versioned manifest.
3. Import it into an inactive cloud Intern and check counts and hashes.
4. The local side writes a tombstone and gives up authority.
5. Cloud activates a new epoch.

Before the tombstone, an abort is safe. After it, the move only goes forward.
Old binaries cannot reopen a moved profile. Credentials never move with the
data.

## Order and gates

| Step | Gate before the next step |
| --- | --- |
| 0. Cut memory code | Intern tests green. `memory.rs` under 300 lines. No new command types |
| 1. Behavior | The 10-request set shows one issue and one thread for related work |
| 2. Drive + sharing | Chat uploads run through Drive in staging. A cross-scope read is denied. A sharing change takes effect on the next request |
| 3. Machines | An Intern turn keeps its computer awake and never crashes the guest. Waking Intern A starts no turn for Intern B |
| 4. Cloud authority | The original desktop is off and a worker still finishes, reports and updates the digest |
| 5. Transfer | A crash at each transfer boundary leaves exactly one active home |

Steps 0 and 1 are local and can merge on their own. Steps 2 and 3 do not depend
on each other.

## Decisions for you

1. Can organization admins open members' private Drive items? Today's chat policy
   says yes.
2. Should chat uploads stay transient by default (deleted after delivery, or
   after 7 days) with "keep" as an option? Or keep everything until deleted?
3. Decided: no hard thread or machine limits; behavior decides.
4. Should Intern workers share the coordinator's computer by default, with their
   own computer only for parallel writers, as proposed?


## Decision log

- 2026-12-10: Intern authority stays in the engine on the Intern's own cloud computer, instead of moving to PostgreSQL. It reuses the engine rules unchanged; the server keeps read-only copies.
- 2026-12-10: Threads share the Intern's computer in the first release. Separate computers for parallel writers come later.
- 2026-12-10: An Intern's computer uses the existing large size (8 vCPU / 32 GB, 8 machine minutes per awake minute) on every plan, including Cloud. Create it with `purpose: "intern"`; the server picks the size and skips the Cloud Max check for that computer only. Cloud threads started from it use the default size.
- 2026-12-10: No hard thread or machine limits. The Intern decides how many threads to start and how long a brief is, steered by its guides. New Interns default to the engine's maximum of 32 threads; the 4 KB brief cap and the planned machine budget were dropped.
- 2026-12-10: A cloud Intern's files live on the scope Drive (R2), not in its computer's SQLite. Every version of a file used to stay in SQLite forever, which slowly fills a single shared machine. Local Interns keep SQLite.
- 2026-12-10: Opening cloud Interns from the desktop app moves to the next version. The hosted web app is the client for the first release.
- 2026-12-10: Reversed: an Intern no longer gets one large machine. A busy large machine on every plan uses up the idle time the pricing depends on. The coordinator gets a default-size computer that sleeps between turns, and each thread gets its own default-size computer that sleeps when idle. Sizes follow normal plan rules.
- 2026-12-11: No transfer of existing local Interns. Each Intern stays where it was created; a user picks local or cloud when creating one. The planned freeze/export/import step is dropped.
- 2026-12-11: Web app work for cloud Interns (a create flow, the read-only view while asleep) moves to a later release. The server routes and the `CloudInterns` method stay for when it comes back.
- 2026-12-11: A brief may name files the Intern already found relevant, as Links, so the thread doesn't repeat that reading. It still doesn't prescribe the files to change.

- 2026-12-14: Desktop creation and opening are implemented on the cloud Interns
  desktop branch. Creation chooses local or Cloud; Cloud provisions a dedicated
  default-size computer and initializes its engine through the account transport.
  Read-only snapshots populate the existing desktop list without waking compute.
  Worker snapshots include their separate computer/session locations. This needs
  new desktop, cloud guest and cloud server builds; hosted web creation stays deferred.
