# Computers

One app holds a connection to every computer the user works on: this computer, their other desktops (account or paired links), and cloud computers. Every project, chat and tab belongs to one computer. Nothing switches the whole app to another computer, and one computer going offline changes only its own rows.

## Rules

- **One connection owner per computer.** Each computer's connection has a single reconnect loop. Nothing else retries it.
- **Losing a connection keeps the computer.** An involuntary disconnect keeps the computer, its cached projects, chats and last transcript, shown as offline. Only an explicit removal (or an account change) clears it.
- **Health is not freshness.** Whether a computer answers right now and how old its cached data is are tracked separately. Cached data never pretends to be live.
- **Cloud work runs through this computer.** Cloud chats, the cloud sidebar, billing and handoff always use this computer's own engine. Another desktop closing never affects them.
- **No silent fallback.** Settings, new chats and actions for a computer that is offline say so; they never quietly use this computer instead.
- **Often-offline computers don't block.** Anything that waits for every computer skips one that is connecting or offline while another can answer.

## Current state (2026-12-09)

- Each computer is a whole `AppState` with one `engine`; another computer opens as a separate remote-workspace `Shell` (`crates/ui/src/shell/remote_workspaces.rs`, `open_remote_workspace`). When it is active, `Shell::render` returns that whole Shell, so the top bar, composer, tabs and settings all become the other computer's.
- The sidebar already merges computers (`render_multi_computer_sidebar`), with per-computer status and a saved snapshot per computer (`remote_workspaces/registry.rs`).
- Each computer has a health (`computers::Health`: connected, connecting, offline, blocked with a reason) and, separately, a freshness (`computers::Freshness`: live, or cached as of when it was last live, kept in `AppState::cached_as_of` and the saved snapshot's `seenAt`). The sidebar heading shows the health word with a note on how old the cached data is; an offline computer's sessions never show as working. Losing a connection keeps its projects, chats and transcript; only Remove or an account change clears them.
- Cloud work has one owner: `crate::computers::local_engine` (the engine of the state the first shell claimed, the same one `Computers::local_engine` returns). Cloud chats, the cloud sidebar, billing, usage and cloud computer create/wake all use it; `EngineHandle::controller()` is gone. Other computers' states run their account watches on it too, and only this computer's shell lists cloud rows. A view's own computer work (imports, sources, dictation, chat links, the handoff move itself) uses `crate::computers::serving_engine`: its computer's engine, or this computer's for a cloud computer's view.

## Phases

0. Cloud chats always use this computer's engine; a transient loss never revokes a chat.
1. Extract a `Computers` registry (computer id → connection, recipe, state, health, freshness) with this computer pinned first; `local_engine()` and `engine_for(id)`. No visible change.
2. One owner for cloud: delete `controller()`; every cloud path uses `local_engine()`; cloud rows render once, from this computer.
3. Per-computer health and freshness; no involuntary path clears a computer's state.
4. Tabs, activity, pins and navigation carry a computer id (`ChatRef`); saved entries without one mean this computer.
5. One main pane: the root Shell keeps its chrome and shows the focused chat's surface, built against its computer's engine.
6. Retire the remote-workspace Shells.
7. Settings get a computer selector; each project remembers its default computer for new chats, with no fallback when it is offline.

## Open questions

- Keep relay-synced devices (`targetDeviceId`) as a second route to a computer that also has a direct link, or retire it?
- Default sidebar layout: computer groups, merged projects or activity?
- An offline computer's chat: read-only cached history, or queue messages until it returns?
- A project's default computer: last used, or pinned?
