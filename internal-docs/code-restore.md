# Restoring code to a reply

A reply's footer has a Restore code button after Fork. It puts the chat's folder back to how it was when that reply ended, after a confirmation that lists every file. A row in the transcript records it, with Undo. Chats outside a Git repository do not have the button.

The engine code is `crates/engine/src/diff_sync/restore.rs` (plan and write), `crates/engine/src/diff_sync/turn_snapshot/history.rs` (what is saved) and `crates/engine/src/rpc/code_restore.rs` (who may, the transcript row, telling the agent).

## What is saved

When a turn ends, the engine saves the folder as a Git tree under the reply's id. It holds tracked files and untracked files Git does not ignore. Objects go into Zuse's own data folder, `turn-snapshots/history/<chat>/`, never into the repository, and only what the repository does not already have.

Files are saved byte for byte. Git may store other line endings or another encoding than on disk (`core.autocrlf`, `text`, `eol`, `working-tree-encoding`); for those files the saved tree holds the bytes on disk, and restoring writes exactly those (`turn_snapshot/exact.rs`). Files behind a content filter, such as large file storage, go back through the filter instead.

The next prompt waits only for the folder to be read, not for the objects to be packed.

Limits per chat:

- 50 saved states. Turns and restores both count. They are trimmed in batches, so a few more can be there for a while.
- 1 GiB. Past it, the older half of the states goes, so far fewer than 50 can remain. A single state may be larger than the limit.
- 30 days since a state was last saved or removed. Opening the confirmation does not count as use.

Deleting the chat deletes them. Replies from before this feature, and replies that a steer cut off, have nothing saved.

## What a restore changes

| In the folder now | After the restore |
| --- | --- |
| Changed since the reply | Restored |
| Created since | Removed |
| Deleted since | Brought back |
| Renamed since | New name removed, old name brought back |
| Edited by hand, outside this chat's turns | Restored too; the confirmation counts these files |
| Tracked, but matching an ignore rule | Restored like any tracked file |
| Untracked and ignored by Git | Left alone |
| Ignored at the reply and added to Git since (`git add -f`) | Left alone, and named: it was not saved, so it may have been there |
| Submodules and nested repositories | Left alone, and named in the confirmation |
| Untracked files too large to save | Left alone, and named in the confirmation |

It never moves the branch, HEAD or the index. Commits made since stay, so restored files show up as uncommitted changes. If the folder was on another branch then, the confirmation says so.

Too large to save means an untracked file over 8 MiB, or untracked files that together pass 10,000 files or 256 MiB. An untracked folder past those totals is left out whole, however small its files are; when the rest still passes them, the largest files and folders are left out first. Tracked files are always saved.

While files are written, new turns, Git actions, branch switches and file edits made through Zuse in this folder wait. Other folders are not held up.

Empty folders are not brought back, because Git does not record them.

## Undo

The current files are saved, and the transcript row is written, before the first file changes. If writing fails, the files are put back. If that fails too, or the engine stops halfway, the row is there and its Undo brings back the files from before.

Undo is the same restore aimed at that save, so it also brings back hand edits. While the files are exactly as the restore left them, it runs without asking and changes the restore's own row to "Code restore undone". If anything changed since, it lists what else would change, saves the current files too, and leaves a row of its own whose Undo brings those back. A row offers Undo as long as files are saved under it.

## When it is not possible

The dialog says why: nothing was saved, too far back, the chat moved to another folder, the saved files need objects the repository has since dropped, or a turn is running in this folder (this chat or another one).

`PreviewCodeRestore` returns the file list and an `expected` value naming the state it was computed from. `RestoreCode` takes that value back and refuses if the folder changed in between.

## The agent

Every chat working in the folder is told once, at the start of its next turn, through the same activity note that carries other events. The conversation itself is not cut.
