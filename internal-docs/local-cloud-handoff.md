# Chat handoff between cloud computers and devices

## Cloud to a connected device (phase 1)

One chat has one active location. **Handoff** in a cloud chat's environment
summary moves the chat to a connected macOS or Linux engine: this computer, or
another of the user's devices reached through `targetDeviceId` forwarding.

Order of operations:

1. The destination engine creates a handoff record on the server. From then on
   the server admits no new command for that cloud chat (the fence). The
   server refuses when the runtime lacks the `rust-chat-handoff-v1`
   capability ("Update computer to hand off") and when messages are queued
   on the server. Other chats on the computer do not block it.
2. The export starts, then the current turn is interrupted, so the computer
   sees whether a turn was running. It waits for the turn to stop, captures a
   checkpoint (format 2, below) from its checkout and its own transcript, and
   uploads it to R2 through presigned part links minted for that record.
   Bytes never pass through the API server or Postgres. The capture is
   refused, naming the chat, only when another chat works in the same folder
   (see "Capture fence").
3. The destination claims the record (only one claim can succeed), downloads
   the parts through presigned GET links, fetches the base commit from GitHub
   with its own credentials and restores the checkpoint into
   `~/zuse/cloud/handoff/<owner>-<repo>/<chat>`: a new worktree of the user's
   clone when one exists, otherwise a fresh clone. It shares the checkout-sync
   root (`ZUSE_CLOUD_SYNC_ROOT` or `~/zuse/cloud`).
4. The destination creates the local chat with the full transcript and a
   "what moved" note for the agent: branch, base, restored files, files left
   behind and why, stopped processes, and the new working folder. When the
   same agent CLI runs on both sides, its native session log is copied with
   its recorded working folder rewritten, so the session resumes. Otherwise a
   fresh session starts seeded from the transcript.
5. The destination completes the record. The server marks the cloud chat
   "Moved to <device>" and hibernates the cloud computer with its disk kept,
   unless another chat on it is still running.
6. When the move stopped a running turn, the destination continues it: the
   first queued message is "Continue the task that was interrupted by the
   move.", led by the "what moved" note (which also says when a pending
   approval was cancelled), followed by the messages that were queued on the
   source. An idle chat starts nothing on its own.
   The checkpoint is deleted a day after a successful restore.

A handoff never pushes to GitHub. A failure before completion releases the
fence and leaves the cloud chat where it was.

### On the destination

`MoveCloudChat` (`rpc::cloud_move`) runs the steps above detached from the
request and streams `preparing`, `uploading`, `restoring`, `starting`, then
`done` (with the chat, its folder and step timings) or `failed` (with the
reason, also recorded on the handoff). A repeated request id follows the same
move; the local chat id comes from the handoff id, so a retry after a
crash finds the same chat. It is device-addressable and refused on cloud
computers.

- Server calls go through `cloud::handoff::Server`: create, interrupt (a
  server-admitted `interrupt` command, which the fence allows), export (wakes
  the computer and calls `ExportHandoffCheckpoint` there), poll, claim,
  complete and fail.
- Parts are downloaded six at a time, opened and written at their offsets;
  the whole file must match the SHA-256 the computer committed.
- The project is the user's clone of the repository when one is open here
  (matched by normalized remote); otherwise the new folder becomes a project.
- Tool results that moved are saved under the new chat's references. Images
  and visuals arrive as named placeholders.
- The note is stored under the engine's data folder and put in front of the
  next prompt once, so a restart before that prompt keeps it.

### Capture fence

A capture reads the chat's folder, so no agent may write there meanwhile.
The engine resolves the chat's Git worktree root and fences only the chats
whose folder is inside it or contains it: under the computer-wide archive
lock (briefly) it checks that none of them has a turn, background work, a
turn being admitted or a voice call, then registers them in a per-chat fence
and releases the lock. Their new turns and steers wait for the capture;
chats in other folders keep running. Another running chat in the folder
refuses the capture with "“<title>” is working in the same folder." A
running turn of the chat itself is stopped as the Stop button does (queue
paused; messages held for the turn's end stay queued), settled and flushed
before the capture. The checkpoint's conversation records `interrupted`,
`approvalCancelled`, `queued` and `queuePaused`.

### Checkpoint format 2

`zuse_handoff::v2` captures without changing the source branch, index,
worktree or stash:

- A Git bundle holding history from the newest commit a remote-tracking ref
  already has (merge-base with the branch's upstream or `origin/<branch>`,
  else with the remote default branch) up to a stash-shaped commit `W`. `W`'s
  parents are `HEAD`, the index commit `I` and, when there are any, the
  untracked commit `U`. Without any remote history the bundle carries all of
  it.
- A manifest with the source `HEAD`, its tree, the index and worktree trees,
  the base and the ref it came from, the relative working folder, the paths
  that moved, the paths left behind with reasons, the conversation and named
  attachments (an agent's native session log).

Left behind and listed: ignored files (`.env`, `node_modules`), untracked
files over 2 MB, symbolic links pointing outside the repository, nested
repositories, changed Git LFS files (committed LFS pointers move as
pointers), non-UTF-8 names, and anything outside the repository. Refused: a
merge, rebase, cherry-pick, revert or bisect in progress, and unresolved
conflicts. The archive limit is 200 MB.

Restore needs a clean checkout of the same repository that holds the base.
It fetches the bundle under `refs/zuse/handoff/received/<id>`, checks out the
branch (or a `-handoff` suffixed name when that branch already holds other
commits or is checked out in another worktree), sets the worktree to `W`, the
index to `I`, re-records intent-to-add paths and writes untracked files.

### Move back (later phase)

The server record keeps what a move back needs: the source `HEAD`, `HEAD`
tree and worktree tree at handoff, the cloud workspace id and the base
commit. If the cloud checkout still matches them, a move back applies only
the newer work into the original folder; otherwise it lands in a new
worktree.

## Local-to-cloud task handoff

The goal is automatic continuation of local work on a cloud computer. Build and
verify that handoff independently before adding laptop lid or sleep observation.

### Fast automatic continuation

The current explicit export/stage implementation is a transport building block,
not the latency architecture for automatic sleep handoff. A full repository
bundle created after a sleep notification puts too much work on that path.

For continuity-enabled tasks, the intended design is:

1. Keep task ownership, conversation history, continuation state and checkpoint
   receipts durably accessible to the cloud coordinator while tools run locally.
   A locally owned native harness requires explicit checkpoint/restart support;
   moving a tool destination alone does not migrate that harness's agent loop.
2. Publish changed-file checkpoints during work, coalescing bursts and uploading
   missing content by hash. Pin each checkpoint to its Git base, index/worktree
   state and conversation boundary. Upload bytes before atomically acknowledging
   a complete manifest; interrupted uploads must not replace the last usable one.
   The existing full-history ZIP remains a manual/bootstrap fallback, not the
   payload regenerated for every background change.
3. Use prepared project images and repository object caches. Start or resume
   compute only when a handoff is requested or offline policy admits one. Follow
   the existing prohibition on warm pools and speculative machine allocation.
   Once admitted, overlap compute startup with any remaining content transfer.
4. Treat a sleep event as an early handoff hint and try a bounded final flush.
   The server must also be able to initiate continuation after the device goes
   offline, without receiving another message or upload from that device.
5. Before admitting cloud continuation, acquire a new execution generation and
   fence the old runtime's commands, transcript publication and reconnects.
   On wake, stop/quarantine stale local processes and reconcile their checkout;
   never merge their late writes blindly into the active cloud workspace.
   Running shell processes are not portable checkpoints.

Lid closure on macOS is forced sleep. Its notification can help with a final
flush, but is not a reliable window for a complete upload, machine launch and
activation round trip. Continuation therefore uses the latest fully uploaded,
acknowledged checkpoint. Edits that never reached cloud storage remain local;
checkpoint age must remain visible to the continuation policy.

The fast-path acceptance target is seconds, not a mandatory minute-long startup.
Measure offline detection, checkpoint freshness, prepared-image readiness,
runtime enrollment, ownership transition and first resumed agent action
separately. Existing provider command-ready samples do not establish end-to-end
handoff latency. Keep cold environment preparation and large unsynced uploads
outside fast-path claims. No fast automatic continuation path is implemented yet.

### Implemented: portable checkpoint transport (format 1)

`zuse-handoff` captures a Git bundle containing the current HEAD and its local
history, separate binary patches for the index and worktree, `git add -N`
(intent-to-add) paths, non-ignored untracked files, the relative working
directory, and caller-owned conversation data. It
does not commit, stash, reset, or otherwise change the source checkout. Ignored
files, Git credentials/configuration, native provider session stores and running
processes are not transferred. The receiving admission layer must install the
repository remote from its trusted project configuration.

The engine exposes two device-addressable RPCs:

1. `ExportTaskCheckpoint { chatId }` returns `{ path, sha256, sizeBytes }`.
   The owning engine fences the chat's folder during capture (see "Capture
   fence"), stops the chat's own running turn, and carries queued messages.
   Conversation data contains the title, configuration and transcript, with
   historical input requests resolved, plus the full tool results (`toolOutputs`,
   keyed by the transcript's output/diff reference) saved on that computer.
   It omits native runtime session ids.
2. Copy the returned attachment through `ReadAttachmentChunk` and the receiving
   engine's existing `UploadChunk` / `UploadCommit` transport. Use its existing
   chunk encoding conventions. Cloud RPC uses the authenticated workspace
   connection; this introduces no new credential channel.
3. `StageTaskCheckpoint { requestId, uploadPath, sha256 }` on the receiver
   verifies and restores the upload in private engine-owned storage, then
   returns `{ requestId, checkpointSha256, destinationDeviceId }`. Persist this
   identity before proceeding. A retry with the same bytes returns the original
   receipt and never replaces the received checkout; different bytes under the
   same request id fail.

The library publishes the restored checkout and receipt together by renaming a
fully written temporary directory. On Unix, file/directory data is synced before
the receipt is acknowledged. Validation/apply failures leave no usable checkout.
Limits are 20 MB of transport and expanded archive data, 10,000 untracked files,
and a 20 MB/10,000-file committed tree and index. Symbolic links, submodules,
nested repositories, non-UTF-8 file names, attached images/files (user prompt
attachments as well as agent images and visuals), tool results missing from the
local store and subagent documents are refused explicitly in this first format,
naming the reason and, for files, the path. Staging folders a crashed receive
leaves behind are swept after an hour. Shell commands, native provider credentials, provider session
ids, and historical permission grants must never become destination authority.

Staging is intentionally inert: it creates no conversation, changes no source
ownership, and starts no execution. These RPCs are transport primitives; the
move to the cloud below is built on the same checkpoint format.

### Device → cloud: Hand off to Cloud

Local Git chats show **Hand off** in the environment card. Its side menu lists
destinations; today that is **Cloud**. A chat working in the same folder, a
missing cloud project for the repository, or a signed-out account disables
Cloud and its tooltip says why. A running turn of this chat is stopped first
("Stopping this turn…"), like Stop.

`MoveChatToCloud {chatId, expectedAccountId, expectedOrganizationId, requestId,
create}` (device, streamed `MoveProgress`) runs in the engine:

1. Marks the chat as moving (`<data>/handoff-moves/<sha256(chat)>.json`), which
   refuses new turns and edits here.
2. In parallel: creates a new cloud computer for the repository's cloud project
   through `POST /v1/cloud/workspaces` (no first message,
   `idempotencyKey = handoff:{requestId}`), and captures the chat (stopping its
   turn, settling writers) into a checkpoint. Its queue is paused.
3. `POST /v1/cloud/workspaces/{id}/handoffs/to-cloud` records a `to-cloud`
   handoff for the computer's initial conversation, which must be empty, and
   returns presigned PUT links. The desktop seals the parts (AES-GCM) and puts
   them straight into object storage; `POST /v1/cloud/handoffs/{id}/commit`
   checks every part is there. No bytes pass through the API server or Postgres
   and nothing is pushed to the Git host.
4. The desktop asks the computer to `ImportHandoffCheckpoint {handoffId,
   chatId}`. The runtime claims the handoff
   (`POST …/runtime/handoffs/{id}/claim`, GET links), downloads and opens the
   checkpoint, fetches its base from the Git host, restores staged, unstaged and
   untracked work and unpushed commits, imports the history (the agent's native
   session continues when it is the same agent CLI, otherwise a summary plus
   recent turns), leaves the agent a "what moved" note, and completes
   (`POST …/runtime/handoffs/{id}/complete`). Completion deletes the checkpoint
   objects; the expiry sweep is the backstop.
5. The desktop marks the chat moved, then continues on the server: an
   interrupted turn first, then the carried queued messages, as task commands
   the server admits.

While a `to-cloud` handoff is active the cloud conversation is fenced; a
completed one is not. The card then shows **Moved to Cloud** (opens the cloud
chat) and **Move back**, which runs the existing cloud → device move
(`MoveCloudChat`) and records the chat that continues here ("Moved back").
`LocalChatMove {chatId}` reads the marker; while it is set the chat's
composer stays in place, disabled, reading "Moved to Cloud — continue there or
Move back". Computers whose runtime lacks
`rust-chat-handoff-to-cloud-v1` are refused before anything uploads. A failure
before the import completes clears the marker and releases the queue, leaving
the chat here and active.

### Next: source fencing and cloud admission

The coordinator needs a durable request id and account/workspace binding spanning
source quiescence, export, upload, staging, destination adoption, and continuation.
Before capturing an active task it must fence new source dispatches, pause its
queue, stop and settle agent/background writers, and retain a continuation
checkpoint. Other agents and terminals sharing the checkout also need settlement;
the filesystem admission barrier alone does not stop external editors/processes.

Destination adoption must be a server-admitted operation bound to the immutable
checkpoint digest and workspace generation. The cloud runtime's canonical task
RPC guard currently prohibits conversation/configuration creation around its
Postgres command lane. Do not implement adoption by calling an unrestricted
guest `Run`, importing a conversation through opaque RPC, or treating a staged
receipt as permission to execute. The admitted adoption must verify the format,
install history and a destination-scoped configuration, assign fresh runtime
session ids, reconstruct the cwd under the admitted checkout, and persist its
receipt before admitting exactly one continuation command.

Only after destination adoption is confirmed may the source mark the handoff
complete. A dropped connection or timed-out activation has an unknown outcome:
query/retry the same request; never automatically restart the source. A failure
known to precede activation may roll back source fencing without discarding its
checkpoint. Queued messages, attachments, subagent documents, local MCP dependencies and
machine-specific paths need explicit portability policies before active-task
handoff is enabled.

### Verification

`cargo test --locked -p zuse-handoff` exercises real repository round trips,
including local history, staged/unstaged edits, deletions, binary/untracked files,
ignored files, executable permissions, detached HEAD, integrity/path rejection,
idempotent receipt recovery and concurrent delivery.

`cargo test --locked -p zuse-engine --lib checkpoint_rpc_transfers_a_conversation_without_admitting_execution`
exercises export, attachment transport and staged receipt on two independent
engines, and asserts that no destination conversation or agent is created.

Lid-close automation, cloud-admitted adoption, live cloud continuation and wake
reconciliation remain unimplemented and unverified.
