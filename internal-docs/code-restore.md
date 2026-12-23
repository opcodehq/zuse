# Restoring code to a reply

A reply's footer has a Restore code menu beside Fork. It puts the chat's folder back to how it was when that reply ended, after a confirmation that lists every file. A row in the transcript records it, with Undo.

The engine code is `crates/engine/src/diff_sync/restore.rs` (plan and write), `crates/engine/src/diff_sync/turn_snapshot/history.rs` (what is saved) and `crates/engine/src/rpc/code_restore.rs` (who may, the transcript row, telling the agent).

## What is saved

When a turn ends, the engine saves the folder as a Git tree under the reply's id. It holds tracked files and untracked files Git does not ignore. Objects go into Zuse's own data folder, `turn-snapshots/history/<chat>/`, never into the repository, and only what the repository does not already have.

Limits per chat: the last 50 turns, 1 GiB, and 30 days without use. Deleting the chat deletes them. Replies from before this feature, and replies that a steer cut off, have nothing saved.

## What a restore changes

| In the folder now | After the restore |
| --- | --- |
| Changed since the reply | Restored |
| Created since | Removed |
| Deleted since | Brought back |
| Renamed since | New name removed, old name brought back |
| Edited by hand, outside this chat's turns | Restored too; the confirmation counts these files |
| Ignored by Git | Left alone |
| Submodules and nested repositories | Left alone, and named in the confirmation |
| Untracked files too large to save | Left alone, and named in the confirmation |

It never moves the branch, HEAD or the index. Commits made since stay, so restored files show up as uncommitted changes. If the folder was on another branch then, the confirmation says so.

Empty folders are not brought back, because Git does not record them.

## Undo

The current files are saved before anything is written. Undo is the same restore aimed at that save, so it also brings back hand edits. It runs without asking while the files are exactly as the restore left them, and otherwise shows what else would change. Only the newest restore row offers it. An undo can be undone.

## When it is not offered

The menu asks `GetCodeRestore` when it opens and shows the reason in place: nothing was saved, too far back, the chat moved to another folder, the saved files need objects the repository has since dropped, or a turn is running in this folder (this chat or another one).

`PreviewCodeRestore` returns the file list and an `expected` value naming the state it was computed from. `RestoreCode` takes that value back and refuses if the folder changed in between.

## The agent

Every chat working in the folder is told once, at the start of its next turn, through the same activity note that carries other events. The conversation itself is not cut. "Restore code and fork from here" also opens a fork whose conversation ends at the reply. The restore row and its Undo stay in the original chat.
