# Cloud Zapper computers

Each cloud Zapper owns one cloud computer. The Zapper lives on that computer: its coordinator, its files and its worker bookkeeping. The computer is not a chat. It never appears in Threads, in a project's chat list or in the cloud sidebar. It is found, shown and deleted through its Zapper.

## Before this change: a chat-shaped computer

A Zapper computer is an `api_cloud_workspaces` row, the same table and create path as a cloud chat:

- **Create.** The app sent `CloudCreate` (`POST /v1/cloud/workspaces`) with a `projectId`, `purpose: "zapper"` and the idempotency key `zapper:<zapperId>`. The server gave it a `chat_id` and an `initial_session_id` like any chat. It sealed `computerPurpose: "zapper"` (and, since #943, the Zapper's creation command under `zapperLaunch`) into `request_config`.
- **Listed as a chat.** `GET /v1/cloud/workspaces` returned every row. `Workspace::public()` had no purpose field, and nothing in `crates/ui`, `crates/viewport`, `crates/engine` or `crates/cloud` filtered on `computerPurpose`. So the computer showed in the cloud sidebar under its project, in Threads with a cloud mark (titled after the Zapper), and in the engine's saved sidebar list (`engine/src/cloud/sidebar_cache.rs`).
- **The create put it in the sidebar directly.** On success the Zapper form passed the computer to `note_created_cloud_workspace`, so it appeared as a chat at once.
- **Found through the chat list.** The desktop discovered cloud Zappers by walking every sidebar row and calling `CloudZappers` on each one, every 15 s (`AppState::reconcile_zapper_watches`). A Zapper existed in the app only if its computer was listed as a chat.
- **Separate lifecycle.** The computer slept and woke like any chat; that part is right. It could also be archived from the sidebar like a chat. Deleting the Zapper sent `Delete` to the coordinator on the computer, which woke the computer to remove the Zapper and left the computer itself running and billed.
- **Coordinator and worker chats.** The coordinator chat is a session on the Zapper computer, opened from the Zapper page (`open_cloud_zapper_chat`). Worker threads run either on the Zapper computer or on cloud task computers of their own; the snapshot's `threads` map points each worker at its computer and session.

## Now: the Zapper owns its computer

### Ownership (server)

- There is one computer per Zapper, keyed by the Zapper. The create stays idempotent on `zapper:<zapperId>` (`zuse_protocol::zappers::computer_key`).
- `Workspace::zapper_computer(row)` recognises a Zapper computer by `request_config.computerPurpose = "zapper"`, or by a `zapper:` idempotency key for computers created before the purpose was recorded. `Workspace::zapper_id(row)` reads the Zapper from the sealed launch, falling back to that key.
- Public workspace rows of Zapper computers carry `computerPurpose: "zapper"` and `zapperId` (`COMPUTER_PURPOSE_FIELD`, `COMPUTER_ZAPPER_FIELD`).
- `GET /v1/cloud/zapper-computers` lists the caller's Zapper computers as `{zapperId, workspace, launch}`. Only the Zapper's creator sees its computer; in a team, teammates do not. `launch` is the sealed creation command, which lets the app show a Zapper whose computer is still starting, or failed before it could publish the Zapper.
- `DELETE /v1/cloud/zapper-computers/{zapperId}` deletes the Zapper's computer through the normal delete path. It is idempotent: once the computer is gone (or for a Zapper the caller doesn't own), it answers `deleted: true` with no workspace.

### Never a chat

- `GET /v1/cloud/workspaces?chats=true` (`CHATS_ONLY_QUERY`) leaves Zapper computers out. The flag is opt-in because v0.28.0-preview.8 finds its cloud Zappers in the full list; it keeps getting every row.
- The engine's `CloudWorkspaces` asks for chats only and also drops any row marked as a Zapper computer, so neither the fresh list nor the saved sidebar list carries them. A Zapper computer read on its own (`CloudWorkspace`) is never written into the saved list.
- The desktop's cloud catalog refuses Zapper computer rows: from lists, saved lists and freshly created rows. Threads, project chat lists and every other `cloud_sidebar_workspaces` reader therefore never show them, including computers created before this change.
- The engine's `CloudZapperComputers` reads `GET /v1/cloud/zapper-computers`. The desktop discovers cloud Zappers from that list, not from the chat list: it reads `CloudZappers` snapshots only for Zapper computers.

### Lifecycle

- Sleep and wake are unchanged: the computer sleeps between turns and wakes for the coordinator like any cloud computer.
- The server refuses to archive a Zapper computer (`zapper_computer_not_archivable`); administrative cleanup still can.
- Deleting a cloud Zapper deletes its computer (`CloudZapperComputerDelete`). The Zapper lives only there, so the computer is not woken first. The app drops the Zapper at once.
- The Zapper page shows its computer's state (starting, running, asleep, failed) beside the Zapper's own status (`ComputerStatus`).

### Repository: what "Works in" means for a cloud Zapper

A cloud computer checks out one repository, its cloud project (`rustRepositoryCheckout`). When the computer creates its Zapper, it sets the Zapper's `repositories` to that checkout (`cloudInitialize` in `engine/src/rpc/zappers.rs`). So for a cloud Zapper, the project is the Zapper's repository, not a chat's project, and the server still needs it to know what to check out.

Choice: keep the server contract (`projectId` is required) and keep the "Works in" field on the New Zapper form for Cloud. It names the Zapper's repository, not a chat. With one cloud project it is picked without asking. A no-project Zapper computer would need a runtime that checks out several repositories, or none, and today's runtime does neither.

## Compatibility

- **Released apps (v0.28.0-preview.8).** They call `/v1/cloud/workspaces` without `chats=true`, so they still list Zapper computers and still find their Zappers that way. Their sidebars keep showing them; only new apps hide them. They never call the new routes.
- **New apps against an older server.** The server must ship first. An older server has no `/v1/cloud/zapper-computers`; the engine reads that 404 as "no Zapper computers", so cloud Zappers don't show until the server is deployed. An older server also ignores `chats=true` and has no `computerPurpose` on its rows.
- **Older runtimes.** Nothing changes on the computer; the launch from #943 still applies.

## Not covered here

- Worker threads that run on their own cloud task computers are still ordinary cloud chats. Moving them under their Zapper is separate work.
- Picking the cloud project from a local Zapper's repositories (e.g. the same GitHub repository) when moving a Zapper to Cloud.
