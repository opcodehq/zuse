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

- One window, one set of chrome. The root `Shell` always draws its own sidebar, title controls, settings, pages and dialogs. When the chat in front is on another computer, the main pane shows that computer's surface (`Shell::render_surface_page`): a shell bound to that computer's `AppState` and engine that draws only its conversation, tabs and side panels beside the root's sidebar. A surface never draws a sidebar, title controls, caption buttons or a settings page; asking it for any page other than its chat opens that page in the root window (`Shell::set_route`). Nothing switches the whole app to another computer.
- Chats carry their computer: `computers::ChatRef` (computer key + chat id). Back and Forward record another computer's chat as `NavEntry::ComputerChat`, the saved registry keeps the chat in front (`front`, read from the older `active` key when absent), and closed conversation tabs are keyed by `ChatRef::storage_key`. Anything saved without a computer means this computer. Pins live on each computer's engine under a profile key that already names the computer; the merged sidebar's rows carry their computer as `ComputerRow`.
- The sidebar lists every computer's chats as one list (Pinned, Active, Settled) unless it is organized by project (one project per repository identity across computers, each chat on its own computer) or by device (one group per computer). A row names its computer only when the list holds chats from more than one computer.
- An offline computer's chat keeps its cached transcript; its composer's tray says "<computer> is offline" with "What you write here stays and sends once it is back", and nothing is sent while it is offline, even over a reconnecting engine. Pressing Send holds the message (`Composer::held_send`): the tray says "Sends when <computer> is back" with Cancel, and it sends when the computer answers again, unless it was edited, cancelled or left for another chat. A draft Send was never pressed on just stays. Cloud computers wake through the cloud queue as before.
- New chats pick a computer with the composer's "Run on" chip (`computers::run_on`). The default is the computer last used for the project (`ComposerDefaults::computer_by_project`, by repository identity); picking a project moves the new chat there. A project on one computer shows no chip. An offline default says so and is never swapped. A computer that has dropped off at least twice (`ComputerConnection::often_offline`) is never picked on its own while another can take the chat.
- Settings that live on a computer (Providers, Plugins) show an "Applies to" picker once there is more than one computer. Providers also offers "All computers", which sends each switch and update policy to every connected computer; offline ones keep their values. App preferences have no picker.
- Each computer has a health (`computers::Health`) and, separately, a freshness (`computers::Freshness`). Losing a connection keeps its projects, chats, transcript and drafts; only Remove or an account change clears them.
- Cloud work has one owner: `crate::computers::local_engine`. A view's own computer work uses `crate::computers::serving_engine`.
- What is left of the remote-workspace shells: each other computer's surface is a `Shell` instance made by `Shell::new_surface` (held as `RemoteComputer::surface`). It never draws a window: no sidebar, title controls, caption buttons, splash, settings or other pages, and it never takes the window over. It still does two jobs through `Shell` code bound to its own state:
  - its chat: conversation, tab strip, title row, side panels (files, terminal, changes, browser) and their per-chat layout;
  - its rows in the shared sidebar (`render_sidebar_session_items`, `render_activity_entry`, `collect_shared_project_rows`).
  That code reads `self.state` throughout and its click, drag, rename and pin handlers are bound to the shell that drew them, so a row or panel drawn by the root would act on this computer. Moving it means rewriting the row and chat-surface code as per-computer views that take a computer's state and send their actions to it. Doing that in place would have dropped side panels and row actions for other computers' chats, so it is the next step rather than part of #710.
- Not started: the ordered route list from the decisions below (relay as the last route).

## Phases

All done in #710 except where noted.

0. Done. Cloud chats always use this computer's engine; a transient loss never revokes a chat.
1. Done. A `Computers` registry with this computer pinned first; `local_engine()` and `engine_for(id)`.
2. Done. One owner for cloud; `controller()` deleted; cloud rows render once.
3. Done. Per-computer health and freshness; no involuntary path clears a computer's state.
4. Done. History, the saved front chat, closed tabs and merged rows carry a computer id (`ChatRef`, `ComputerRow`); saved entries without one mean this computer.
5. Done. One main pane: the root Shell keeps its chrome and shows the focused chat's surface, built against its computer's engine.
6. Mostly done. Nothing replaces the window: another computer's shell is only its surface (chat and sidebar rows) beneath the root's chrome. What remains of it, and why, is under Current state.
7. Done. "Run on" for new chats with the rules above; Providers and Plugins name the computer they edit, Providers with "All computers".

## Decisions (2026-12-09)

- **Routes, not extra computers.** A computer has one identity that survives restarts and address changes. A direct link, Tailscale, a LAN address and the account relay (`targetDeviceId`) are routes to that same computer, kept in an ordered list. The connection owner tries them in order, uses the first that answers as the expected computer, and moves back to a higher route when it works again. The relay stays as the last route; it never shows as a second computer. A route is a hint: verify the computer's id before sending credentials, and never fall back to loopback.
- **Sidebar: one list across computers.** Chats from every computer share one list (Pinned, Active, Settled), not one group per computer. A row names its computer only when the list holds chats from more than one. A project that exists on several computers is one project in the list, matched by repository identity, and its chats keep their own computer. Grouping by project stays an optional view.
- **An offline computer's chats stay readable.** The cached transcript stays open, labelled "<computer> is offline"; nothing pretends it is live. The composer keeps the draft ("What you write here stays and sends once it is back") but does not send. Local computers get no server-side queue. Cloud computers are different: they sleep rather than go offline, so sending wakes them through the cloud queue as today.
- **New chats pick a computer in the composer.** The composer shows a "Run on" picker for a new chat. The default is the computer last used for that project; a project on one computer has no choice to make. If that computer is offline, the picker says so and does not swap computers silently. Computers that are often offline (a laptop) are never picked automatically when another one can take the chat.
- **Settings name their computer.** Settings that live on a computer (agents, worktrees, setup) show which computer they apply to, with "All computers" as an explicit edit of the connected ones; offline computers keep their values. App preferences (appearance, shortcuts) stay on this device.
- **Disconnect versus remove.** Losing a connection keeps the computer, its cache and its drafts. Only Remove (or signing out of the account that added it) clears them, and a removed computer stays removed until it is added again.
