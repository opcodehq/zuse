# Local-to-cloud task handoff

The goal is automatic continuation of local work on a cloud computer. Build and
verify that handoff independently before adding laptop lid or sleep observation.

## Fast automatic continuation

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

## Implemented: portable checkpoint transport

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
   The owning engine holds its filesystem admission barrier during capture and
   refuses active agents, background work for that chat, and queued messages.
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
ownership, and starts no execution. These RPCs are transport primitives, not a
completed move-to-cloud feature. Local Git chats expose **Prepare handoff** in
the conversation summary menu. It exports a checkpoint, shows progress/errors,
and explicitly states that cloud transfer and resume are not available yet.
Running local turns disable preparation; a chat's existing history can be
captured between turns. No sleep hook is enabled yet.

## Next: source fencing and cloud admission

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

## Verification

`cargo test --locked -p zuse-handoff` exercises real repository round trips,
including local history, staged/unstaged edits, deletions, binary/untracked files,
ignored files, executable permissions, detached HEAD, integrity/path rejection,
idempotent receipt recovery and concurrent delivery.

`cargo test --locked -p zuse-engine --lib checkpoint_rpc_transfers_a_conversation_without_admitting_execution`
exercises export, attachment transport and staged receipt on two independent
engines, and asserts that no destination conversation or agent is created.

Lid-close automation, cloud-admitted adoption, live cloud continuation and wake
reconciliation remain unimplemented and unverified.
