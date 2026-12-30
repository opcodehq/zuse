# Edit from here

Going back to a message removes it and everything after it from the chat, on every device, in the agent's memory and, if asked, in the files. The wire types are in `zuse_protocol::rewind`; hosts that can do it advertise `message-rewind-v1`.

## History

Only the chat's own computer writes the `messages` list, so it deletes the rows there. That is an ordinary document change: a device that was offline, or runs an older version, merges it and ends up with the same history. The deletion and a small synced `rewind` mark are one change. The mark names the last message kept, so it is spent as soon as anything follows it, and clients offer Undo only until then.

The removed rows, the agent's old session, the goal and the context usage are kept on the host in `rewinds/<hash of the chat id>.json`. Undo puts the rows back. Going back twice in a row leaves one Undo, back to the first state. The file goes when something new is sent or the chat is deleted.

## Agent

| Agent | How it forgets |
|---|---|
| Claude Code | Its session file is copied under a new id, up to the prompt that was removed. This is how its own SDK forks a session. |
| Codex | `thread/fork` with `lastTurnId`. |
| All others | A new session, which gets the messages the chat still shows in front of its first ordinary prompt. They stay owed until the agent answers. |

A copy is made only when the chat and the session agree on how often the prompt was sent (`SessionCut::position`). A message that joined a running turn, a compacted session or a missing file falls back to the new session. What an agent saved outside its session, such as its memory files, stays.

## Files

The state of a worktree before each message's turn is saved in `message-files/`, one pack per different state: up to 50 messages and 128 MB for each chat. It uses the snapshots behind the "Latest turn" review, which itself keeps only the newest.

Putting files back needs a linked worktree that no other open chat uses, without unsolved conflicts. The current state is packed first. After that only files which that copy holds are deleted or overwritten. Ignored files, submodules, files too large to save and anything behind a symlink stay, and are named in `RewindOutcome.notRestored`. `HEAD` never moves. Undo leaves a file alone when it was edited after going back, also between two steps back, and waits while another chat works in the folder. After 30 quiet days only the files that Undo needs are kept.

## Order and failures

The host fences the chat and stops its turn and background work. Then it copies the agent's session, puts the files back, writes the undo record and deletes the rows. A failure before the rows are gone returns the files to where they were before this step, so nothing is lost and an earlier step can still be undone. If the files can't be returned, their copy is kept. A request that has started finishes even when its client disconnects, and asking again with the same `rewindId` changes nothing.

## Not offered

- Cloud chats: the server decides what their history holds.
- Intern chats: an Intern keeps its own record of its conversation.
- Archived chats, chats that moved to another computer, subagents, and messages another chat sent.
- The iPhone and Android apps show the result, without a button of their own. The web app has the button on a phone too.
