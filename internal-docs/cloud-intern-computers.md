# Cloud Intern computers

Each cloud Intern owns one cloud computer. The Intern lives on that computer: its coordinator, its files and its worker bookkeeping. The computer is not a chat. It never appears in Threads, in a project's chat list or in the cloud sidebar. It is found, shown and deleted through its Intern.

## Before this change: a chat-shaped computer

An Intern computer is an `api_cloud_workspaces` row, the same table and create path as a cloud chat:

- **Create.** The app sent `CloudCreate` (`POST /v1/cloud/workspaces`) with a `projectId`, `purpose: "intern"` and the idempotency key `intern:<internId>`. The server gave it a `chat_id` and an `initial_session_id` like any chat. It sealed `computerPurpose: "intern"` (and, since #943, the Intern's creation command under `internLaunch`) into `request_config`.
- **Listed as a chat.** `GET /v1/cloud/workspaces` returned every row. `Workspace::public()` had no purpose field, and nothing in `crates/ui`, `crates/viewport`, `crates/engine` or `crates/cloud` filtered on `computerPurpose`. So the computer showed in the cloud sidebar under its project, in Threads with a cloud mark (titled after the Intern), and in the engine's saved sidebar list (`engine/src/cloud/sidebar_cache.rs`).
- **The create put it in the sidebar directly.** On success the Intern form passed the computer to `note_created_cloud_workspace`, so it appeared as a chat at once.
- **Found through the chat list.** The desktop discovered cloud Interns by walking every sidebar row and calling `CloudInterns` on each one, every 15 s (`AppState::reconcile_intern_watches`). An Intern existed in the app only if its computer was listed as a chat.
- **Separate lifecycle.** The computer slept and woke like any chat; that part is right. It could also be archived from the sidebar like a chat. Deleting the Intern sent `Delete` to the coordinator on the computer, which woke the computer to remove the Intern and left the computer itself running and billed.
- **Coordinator and worker chats.** The coordinator chat is a session on the Intern computer, opened from the Intern page (`open_cloud_intern_chat`). Worker threads run either on the Intern computer or on cloud task computers of their own; the snapshot's `threads` map points each worker at its computer and session.

## Now: the Intern owns its computer

### Ownership (server)

- There is one computer per Intern, keyed by the Intern. The create stays idempotent on `intern:<internId>` (`zuse_protocol::interns::computer_key`).
- `Workspace::intern_computer(row)` recognises an Intern computer by `request_config.computerPurpose = "intern"`, or by a `intern:` idempotency key for computers created before the purpose was recorded. `Workspace::intern_id(row)` reads the Intern from the sealed launch, falling back to that key.
- Public workspace rows of Intern computers carry `computerPurpose: "intern"` and `internId` (`COMPUTER_PURPOSE_FIELD`, `COMPUTER_INTERN_FIELD`).
- `GET /v1/cloud/intern-computers` lists the caller's Intern computers as `{internId, workspace, launch}`. Only the Intern's creator sees its computer; in a team, teammates do not. `launch` is the sealed creation command, which lets the app show an Intern whose computer is still starting, or failed before it could publish the Intern.
- `DELETE /v1/cloud/intern-computers/{internId}` deletes the Intern's computer through the normal delete path. It is idempotent: once the computer is gone (or for an Intern the caller doesn't own), it answers `deleted: true` with no workspace.

### Never a chat

- `GET /v1/cloud/workspaces?chats=true` (`CHATS_ONLY_QUERY`) leaves Intern computers out. The flag is opt-in because v0.28.0-preview.8 finds its cloud Interns in the full list; it keeps getting every row.
- The engine's `CloudWorkspaces` asks for chats only and also drops any row marked as an Intern computer, so neither the fresh list nor the saved sidebar list carries them. An Intern computer read on its own (`CloudWorkspace`) is never written into the saved list.
- The desktop's cloud catalog refuses Intern computer rows: from lists, saved lists and freshly created rows. Threads, project chat lists and every other `cloud_sidebar_workspaces` reader therefore never show them, including computers created before this change.
- The engine's `CloudInternComputers` reads `GET /v1/cloud/intern-computers`. The desktop discovers cloud Interns from that list, not from the chat list: it reads `CloudInterns` snapshots only for Intern computers.

### Lifecycle

- Sleep and wake are unchanged: the computer sleeps between turns and wakes for the coordinator like any cloud computer.
- The server refuses to archive an Intern computer (`intern_computer_not_archivable`); administrative cleanup still can.
- Deleting a cloud Intern deletes its computer (`CloudInternComputerDelete`). The Intern lives only there, so the computer is not woken first. The app drops the Intern at once.
- The Intern page shows its computer's state (starting, running, asleep, failed) beside the Intern's own status (`ComputerStatus`).

### Repository: what "Works in" means for a cloud Intern

A cloud computer checks out one repository, its cloud project (`rustRepositoryCheckout`). When the computer creates its Intern, it sets the Intern's `repositories` to that checkout (`cloudInitialize` in `engine/src/rpc/interns.rs`). So for a cloud Intern, the project is the Intern's repository, not a chat's project, and the server still needs it to know what to check out.

Choice: keep the server contract (`projectId` is required) and keep the "Works in" field on the New Intern form for Cloud. It names the Intern's repository, not a chat. With one cloud project it is picked without asking. A no-project Intern computer would need a runtime that checks out several repositories, or none, and today's runtime does neither.

## Compatibility

- **Released apps (v0.28.0-preview.8).** They call `/v1/cloud/workspaces` without `chats=true`, so they still list Intern computers and still find their Interns that way. Their sidebars keep showing them; only new apps hide them. They never call the new routes.
- **New apps against an older server.** The server must ship first. An older server has no `/v1/cloud/intern-computers`; the engine reads that 404 as "no Intern computers", so cloud Interns don't show until the server is deployed. An older server also ignores `chats=true` and has no `computerPurpose` on its rows.
- **Older runtimes.** Nothing changes on the computer; the launch from #943 still applies.

## Not covered here

- Worker threads that run on their own cloud task computers are still ordinary cloud chats. Moving them under their Intern is separate work.
- Picking the cloud project from a local Intern's repositories (e.g. the same GitHub repository) when moving an Intern to Cloud.
