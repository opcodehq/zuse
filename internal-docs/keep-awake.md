# Keep awake

The engine stops its computer from sleeping while a chat works there. It runs the agents, so the desktop app, `zuse serve` and every connected client get the same behavior.

- **When.** `SessionsEngine::watch_chats_at_work` (`crates/engine/src/sessions/at_work.rs`) lists the chats with a working turn, a background agent or a live call. A chat that waits for an answer isn't in it, and neither is one that only left a process running.
- **Decision.** `crates/engine/src/keep_awake.rs` follows that list, the person's choice and the charger. The choice is in `keep-awake.json` in the data directory. The workspaces open in one process share it and tell each other when one of them holds the computer, but never which chat it is for.
- **System calls.** `crates/keep-awake` has one function that returns a hold and one that says whether the computer runs on battery. macOS uses a power assertion, Windows a power request, Linux `systemd-inhibit`, and WSL a PowerShell on the Windows side. Every one of them ends with the process that holds it, so a crash leaves nothing behind.
- **Clients.** `WatchKeepAwake` streams the choice, the chats it is for, and why it isn't available. `SetKeepAwake` changes the choice. Cloud computers answer both as unknown methods, because the cloud decides when they sleep. While a computer is awake for a chat, the sidebar shows a cup whose card lists the chats and has the same setting as Settings.

`.github/workflows/keep-awake.yml` checks the system calls on macOS, Windows and Linux against `pmset`, `powercfg` and `systemd-inhibit --list`.

It can't prevent sleep that a person asks for, such as closing the lid, or that the system forces to save the battery.
