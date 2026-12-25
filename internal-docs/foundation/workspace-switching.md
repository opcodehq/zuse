# Workspace switching

A switch shows the workspace you picked at once, as you last saw it, and
refreshes it behind. The engine and the network never hold up the first frame.

```
click / shortcut / palette
  -> TeamCard asks for a workspace
  -> Shell::switch_workspace       one update, one frame:
       name the target, paint its snapshot, reset the window's panes
  -> SELECT_ORG to the engine      one at a time, the last pick wins
  -> AppState::bootstrap           the foreground attaches, once
  -> live lists replace the snapshot
```

## Invariants

1. **The first frame after a pick is the target.** No splash, no empty lists,
   no row of the workspace before, no "Loading" for one seen before.
2. **One switch replaces the foreground once.** `Shell::switch_workspace` is
   the path for a switch made here. The account status is the only other
   trigger (another window, a sign-out). A reply never is.
3. **The last pick wins.** Selections are asked one at a time. A pick made
   meanwhile moves the target; nothing attaches until the engine agrees to it.
4. **Work for the workspace before ends quietly.** Its watches are dropped,
   its late replies match nothing, and "Your account changed" is a debug line.
5. **A refused switch goes back** to the workspace the engine still has open,
   with one notice saying why.
6. **A snapshot is only a picture.** Nothing is sent, resumed or billed from it.
7. **A snapshot belongs to one account and one workspace.** It is saved only
   from rows that account's runtime listed completely, and deleted when the
   account signs out, or loses access to the workspace while it is open.
8. **An open Intern rests, it never ends.** Another workspace of the same
   person pauses the connection of a cloud computer; only another user ends
   it. Its state stays, so its chat is on screen in the first frame after the
   return.
9. **What is opened during a switch waits for the engine.** A cloud computer
   opened before the engine has the workspace asks nothing until then
   (`computers::switch_settled`), and never opens as a chat on this computer.

Calls made while the foreground attaches wait for it
(`AppState::engine_when_ready`) instead of failing with "reconnecting".

## What is kept where

| What | Where |
| --- | --- |
| Sidebar rows, projects, chats, sessions, cloud Interns, cloud chats | `<data dir>/workspace-snapshots/<account>/<workspace>.json`, private to the user, and in memory (`state/foreground.rs`) |
| Transcripts of cloud and other computers' chats | their existing stores, unchanged |
| The workspace list and invitations | the switcher card, for the signed-in account; not on disk |

Another workspace's runtime stays in the engine (`runtime_host.rs`); a switch
only moves the foreground.

## What was removed

- The second replacement, started by the `SELECT_ORG` reply.
- "Workspace is reconnecting" for a click during a switch.
- Dropping the switcher card, its list and the window's panes twice per switch.
- The retry loop of a cloud computer's watch while another workspace is open.

## Shortcuts

Workspace 1 to 9, next, previous: Cmd+Option with 1-9, Down, Up on macOS;
Alt with the same keys on Windows and Linux (Ctrl+Alt is AltGr on many
layouts). They are ordinary commands: rebind them in Settings.
