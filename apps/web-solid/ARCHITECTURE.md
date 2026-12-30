# Zuse web client (Solid 2)

A DOM client for the Zuse engine. Desktop (`crates/ui`) is the reference for behaviour and appearance. The engine owns all data; this app shows it and sends requests.

## Layout

| Path | Owns |
| --- | --- |
| `src/core` | Transport, RPC, auth, the store, view state, the selected chat's transcript. Plain TypeScript, no components. |
| `src/core` helpers | `util.ts` (`uuid`, `errorText`, compact `timeAgo`, `maskedEmail`, `deviceOnline`), `paths.ts` (host path handling for folder browsers). Areas import these instead of keeping their own copies. |
| `src/ui` | Tokens (`tokens.css`), the desktop icon set (`Icon`), shared controls (`primitives.tsx`), `clipboard.ts` (`writeClipboard`, works on plain-http origins), `harness.ts` (`harnessIcon`, `harnessTint`), `imageUrl.ts` (the only way to turn image bytes into a URL: raster types get a blob URL, SVG a data URL, anything else octet-stream), `ImageViewer.tsx` (the full-size, zoomable view every image opens in), `markdown.ts` (the one sanitizer for markdown written by agents or third parties: raw HTML shows as text, images become links, no inline styles). |
| `src/shell` | The window frame and theme. It mounts one component per area and never needs editing by areas. Settings, Usage, Plugins, New project and the archive load on demand and are warmed when the first screen is idle. |
| `src/features/<area>` | One directory per area. Each area exports exactly the components named below. |

Area exports, mounted by `src/shell/App.tsx`:

| Area | Exports | Mounted |
| --- | --- | --- |
| `sidebar` | `Sidebar` | Left column |
| `workspace` | `TopBar`, `RightPanel` | Above the chat; right column when `view.rightPanel` is set |
| `transcript` | `Transcript` | Chat body (fills, scrolls) |
| `composer` | `Composer` | Below the transcript. Also renders the landing heading when no chat is selected. |
| `interns` | `InternPage`, `InternSidebar`, `NewInternDialog` | The Intern route (conversation and panel), its sidebar group, and the New Intern dialog over any page |
| `projects` | `NewProject`, `ProjectArchive` | Routes `newProject`, `archive` |
| `settings` | `Settings`, `Usage` | Routes `settings`, `usage` |
| `plugins-cloud` | `Plugins` | Route `plugins` |
| `connection` | `ConnectionGate`, `DevicesSettings`, `AccountSignIn` | Wraps the frame; owns auth, pairing and reconnect screens. May call `setTransportFactory` before `start()` runs. `DevicesSettings` is the Settings → Remote access page (mount it for section `devices`); `AccountSignIn` is the engine-run account sign-in row. |
| `extras` | `Extras` | Always mounted: palette, shortcut help, global overlays. |

`extras` also exports pieces other areas mount: `VisualPart` (a transcript `visual` part: `<VisualPart chatId={id} part={part} />`), `EmptyState`, `Skeleton`, `ErrorScreen`, `ImportChatButton` (the landing's "Import chat" chip), `openPalette`, `openShortcuts`, `openImportChat`, `startVoice`, `endVoice` and `voiceCall`. Session chimes and browser banners live in Settings (`features/settings/alerts.ts`); `extras/notifications.ts` only adds the connection-loss cue and reads the same Settings preference keys.

## Data flow

- `rpc.call(method, params)` returns a promise. `rpc.subscribe(method, params, onItem, onEnd)` returns `{ cancel }`. Method names come from `M` in `core/methods.ts`, generated from Rust with `bun run gen:methods`.
- Interrupted reads fail with a retryable error. Interrupted mutations reject with `RpcError.outcomeUnknown = true`: say the action may have completed; never resend automatically.
- `onConnected(epoch => subscription)` runs on every connection and cancels on disconnect. Use it for standing watches, not component effects. When registered while already connected it runs on the next microtask, so a lazily loaded module finishes evaluating first; still declare module state before any top-level `createEffect` that writes it.
- A dropped connection marks a request as possibly completed only when it is a mutation. `isRead` in `core/rpc.ts` extends the generated list with `Watch*`, `Get*`, `List*`, `Search*` and a few lookups.
- `state` (`core/store.ts`) holds normalized data: `chats`, `sessions` (keyed by chat id), `spaces`, `devices` (records by id), `repos`, `harnesses`, `transcript`, `queue`, `account`, `connection`, `epoch`. Snapshots are merged with `reconcile` so unchanged rows keep identity.
- `view` (`core/view.ts`) holds what is open: `route`, `selectedChatId`, `draftProjectPath`, `rightPanel`, and persisted `preferences`. Use `openChat(id)` and `navigate(route)`. The open chat, draft project and right panel survive a reload (per tab, `sessionStorage`); a restored chat that no longer exists is dropped once the chat list arrives, and an open chat deleted elsewhere moves the view to its project's new-chat canvas (the composer carries the draft over).
- At 800 px and below (`narrowLayout()`) the sidebar is a drawer (`view.drawerOpen`, closed by any navigation) and the right panel fills the window. Show or hide the sidebar with `sidebarVisible()` / `setSidebarVisible()`, never by writing `preferences.sidebarOpen` directly.
- The right panel keeps its own width (516 px by default) when the sidebar or window changes. Source control has no tab: it opens inside Diff, and `openPanel("git")` shows Diff with it open. File icons come from desktop's own tables (`workspace/file-icon-names.ts`), and code colours pass through `transcript/token-color.ts` so replies and diffs read like desktop's.
- The desktop app (`crates/ui`) is the reference for layout, spacing and wording. The sidebar opens on Threads with two-line rows; `density` in `features/sidebar/prefs.ts` switches to one line. `desktopSidebar` in the saved preferences marks that a browser has been moved to that default once, so a later choice of Projects sticks.
- `core/chat.ts` keeps `state.transcript` in sync for `view.selectedChatId` via `WatchDocMessages` (reset plus deltas, with append length and count tripwires that trigger a resubscribe). Text appends mutate a single part, so render parts by key and never rebuild the list on a token.
- Chat-scoped requests use `chatRequest(chatId, params)`, which adds `targetDeviceId`.
- Add a domain to the store when an area needs shared data; keep area-only data in a module-level store inside the area.

## Rules

- Components read `state` and `view`; never copy server data into signals. Local UI state only (menus, hover, drafts in progress).
- Solid 2: do not destructure props. Use `For`/`Show`, `For keyed={false}` for indexed lists, and `omit(props, ...keys)` to forward attributes. DOM types and rendering come from `@solidjs/web`; stores come from `solid-js`. Effects use separate compute and apply callbacks; return cleanup from apply or `onSettled`.
- Store setters mutate drafts. Writes commit on the next microtask; perform dependent reads after that commit, or use the draft inside the same setter. Use `flush` only at imperative boundaries that require committed state, never inside an effect. Reconcile existing subtrees; assign the initial value when the subtree is null.
- Native `data-*`, ARIA and enumerated attributes use string tokens (`"true"` / `"false"`) where the text value matters; boolean false removes attributes in Solid 2.
- Long lists use `ui/virtualizer.ts`, a Solid 2 adapter over `@tanstack/virtual-core`. It reconciles measured rows by index so measurements preserve mounted rows. Replace it with the upstream adapter once a Solid 2-compatible version is published.
- Markdown and agent content are sanitized before reaching the DOM, through `ui/markdown.ts` (also for provider content such as PR descriptions and review comments). Only bundled SVG icons use `innerHTML`. Assistant HTML fences have a separate opaque-origin preview document; they never enter the host DOM as HTML (see `internal-docs/inline-html-previews.md`). Views from MCP servers run two sandboxed frames deep, behind `/mcp-view.html` (see `internal-docs/mcp-apps.md`). Streaming markdown re-renders only the growing list item, table cell or tail block, and spaces out renders that cost more than a few ms; code is tokenized in a worker and long blocks colour only the lines near the viewport.
- Never put engine or agent bytes behind a blob URL yourself: use `ui/imageUrl.ts`, since a blob URL opened as a page runs with this origin.
- Every control is a labelled, keyboard-reachable element. Shortcuts go through `core/keys.ts`; a shortcut's `when` can hand the key back to the browser or the focused editor.
- Store writes that can fail validate first: `applyTranscriptFrame` checks every tripwire before it touches the store, since a throw inside a store write leaves observers stale.
- Avoid descendant `:has()` on ancestors of the transcript; every streamed DOM change re-evaluates it. Use child combinators.
- Colours come from tokens only. Light and dark must both work. Shared surfaces live in `tokens.css` (`--frame`, `--card-border`, `--border-alpha`, `--float-chrome`, `--float`, `--hairline`, `--wash`, `--scrim`, `--tooltip`); area variables alias them rather than repeating values.
- Switches use the `.toggle` class (desktop's 32 by 20 settings switch), via `Toggle` or settings' `Switch`. Tooltips use `.tooltip` (desktop's text tooltip). Dropdown and context menus are non-modal (`modal={false}`): modal menus lock page scroll, and Kobalte can loop forever looking for a scroll parent inside virtualized lists.

## Commands

Node 22.12+ is required (system Node 18 is too old; use `~/.config/nvm/versions/node/v24.18.1/bin`).

```sh
bun install
bun run typecheck && bun run lint
ZUSE_WEB_OUT=/tmp/my-build bun run build   # private output; default is dist/web-solid
node e2e/smoke.mjs                          # real engine + headless Chromium
node e2e/image-viewer.mjs                   # every kind of image opens and zooms
node e2e/transcript/stream-bench.mjs [4]    # per-frame cost of a streaming list/table/paragraph; BENCH_CODE=1500 for code
zuse serve --assets dist/web-solid          # serve the production build
```

`e2e/harness.mjs` provides `buildApp()`, `startEngine({ assets, agent: { reply, chunks } })` with a fixture agent and a disposable profile, and `openBrowser(url)` with `eval`, `waitFor`, `click`, `press`, `type`, `key` and `screenshot`. `window.__zuse` exposes `{ state, view }` read-only for tests.

## Solid 2 dependency boundary

`solid-js` and `@solidjs/web` move together; `@solidjs/vite-plugin` compiles JSX and owns the development checks. `tsconfig.json` points JSX types at `@solidjs/web`, and ESLint uses its Solid 2 configuration. `ZUSE_SOLID_DEV=1` also enables the development runtime and readable output in a production-style build for engine-backed diagnostics.

Kobalte is pinned to `2.0.0-alpha.4`, its published Solid 2 line. Its peer ranges still pin an older Solid 2 RC, so the package overrides keep its primitives and the app on the same stable Solid 2 runtime. The dialog/menu regression checks exercise this boundary. Kobalte's alpha currently emits development relay diagnostics; those upstream warnings remain visible.

## Interns

`WatchInterns` is a standing connection watch. `core/interns.ts` determines ownership, including previous coordinators and thread descendants. Owned threads are excluded from ordinary sidebar and search results; `openChat` opens them as a tab in the Intern's panel while its own conversation stays in front. The regular list waits for the first ownership snapshot to avoid briefly leaking Intern threads. Released workers return to their projects; archived workers remain accessible from the archive.

The panel mirrors desktop Overview, Work, Threads and Drive, with History and detail pages in closable tabs. It starts closed; the Intern's name above the conversation opens and folds it, and its settings open inside it. Commands carry an expected revision and stable command ID. A lost response preserves the exact command for an explicit idempotent retry. Delegated chat IDs derive from that command ID. Document edits/restores carry an expected file version. Display attribution parses the engine envelope without modifying the stored or submitted prompt. Mascots port the Rust engine in `crates/protocol/src/presentation/intern_mascots`, whose tests write `mascots.ts` and `mascot-parity.json`; `node scripts/build-mascot-page.mjs` bundles the same motion for the browser result pages.

Intern inspector tabs follow the desktop icon/label strip. Resource reads coalesce bursts of watch updates into one active request and a trailing refresh; late responses from another Intern are ignored. Reconnect epochs refresh the inspector even when revisions do not change. Server snapshots reconcile into existing rows, and document drafts retain their DOM identity through updates. Composer and Intern surfaces use spacing and background tones instead of decorative borders; the composer editor overrides the global focus ring while controls retain keyboard focus indicators.

## Cloudflare

`bun run build:cloudflare` builds with `/` asset URLs and copies `cloudflare/_headers` into the output; `wrangler.jsonc` serves it as Workers static assets with SPA fallback. The headers match the engine's (nosniff, no referrer, cross-origin isolation); `assets/` is cached immutably and everything else revalidates. No engine runs behind this host: `cloudflare/worker.js` answers `/api/*` with 404, which the app reads as a listener without owner sessions. `bun run preview:cloudflare` runs it locally; `.github/workflows/web-solid-cloudflare.yml` deploys from main when `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` are set.

## Hosted browser

`bash scripts/build-web.sh --solid` builds this client with `/app/` asset URLs.
The existing WASM build remains available without that flag. Deploy the Solid
output as `ZUSE_CLOUD_BROWSER_ASSETS` on the cloud server built with its
`hosted-browser` feature. The server's root redirects to `/app/`. Both
`ZUSE_CLOUD_BROWSER_ORIGIN` and `CLOUD_PUBLIC_API_URL` must name the same exact
HTTPS origin; a second public hostname must redirect to that canonical origin.

Register `<canonical origin>/app/` as a redirect URI on the configured WorkOS
client before enabling browser sign-in. Hosted sign-in uses a same-tab AuthKit
redirect and server-held PKCE verifier, bound to the opaque browser session.
The authorization code and state are removed from the address before analytics
starts, then redeemed once over the authenticated controller RPC. The controller
stores refresh credentials only in memory. Controller restarts/expiry require
sign-in again.

`controllerReady` from `/api/session/check` enables the hosted app. The controller
serves only methods marked `.hosted()` in `crates/protocol/src/methods/spec.rs`,
and each call names the account and workspace it expects (`bound()` on the
client); a mismatch is refused. There is no computer behind it, so anything
read from a computer (local Git pull requests, voice, usage, chat import,
worktrees, account computers) is hidden when `hostedBrowser()` is true. A person
can still open their own computer with its connect link.

Onboarding lives in `plugins-cloud/cloud/onboarding.ts`, with a path for a new
workspace and one for an accepted invitation, followed by `features/tour`. The
sidebar's `features/checklist` lists what is left, and `features/switcher`
changes workspaces. Completion is keyed by account and organization in browser
storage. Settings adds Workspace, Billing, Slack, Base computer, AI
subscriptions and Environments (`HOSTED` in `settings/Settings.tsx`). Default
models come from the cloud catalog under `CLOUD_DEVICE`.

Plugin sign-in leaves the page and returns with `plugin_ticket` and
`plugin_tenant`; `takePluginReturn()` removes both from the address before
analytics starts.

A cloud chat opens `#cloud=` public metadata in its own frame. `CloudTransport`
holds a `CloudEnvironment` subscription and forwards engine requests through
`CloudRpc`; account and cloud settings remain on the controller. The normal chat,
Intern, thread, workspace and transcript surfaces therefore run against the
selected cloud engine. Account changes close access.

Subagent chips open the Agents surface. It tries the frozen transcript blob first,
then watches the original subagent doc, preserving the source chat's device route
for copied spawn chips. Closing/hiding the panel cancels its watch; reconnects
refresh it. Only spawn calls can link to subagent docs.

Production OAuth, provider allocation and live domain routing require deployment
verification separately.

Hosted onboarding follows desktop `Wizard` geometry (520px welcome/account
column, 56px top inset, 24/30 headings, accent progress rail and footer actions).
Cloud creation and Settings share `ui/ModelSelect`, a searchable provider-rail
menu using desktop icons, 28px model rows and keyboard navigation. Permission
and repository controls use the shared non-modal menus. The conversation
composer follows the current desktop model_menu/model_detail implementation:
a 344px list with a full-height provider rail and a separate 240px hover/keyboard
detail card. The card has a dither header, pill reasoning slider, pixel-icon
fast/favorite/default toggles, and a catalog-gated 200K/1M context switch.

These scripts walk the real interface over stand-in services and save
screenshots. Each takes `dark` or `light`; `ZUSE_PREVIEW_OUT` sets the folder:
`e2e/capture-onboarding.mjs`, `capture-hosted-app.mjs`, `capture-cloud-settings.mjs`,
`cloud-chat.mjs` and `capture-cloud-interns.mjs`. `workspace-settings.mjs` checks
the Workspace page.

Intern forms use execution-device model catalogs through `interns/Controls.tsx`;
worker/coordinator models are selected from the same provider menu as Cloud.
Issues open in closable panel pages; editing stays in the page and retains drafts across tab switches.
The hosted app shows a cloud Intern in a frame styled by `plugins-cloud/cloud/cloud-task.css`, which hides
a page until it has both `data-shown` and `data-loaded`; its text is readable while hidden, so tests check visibility.

Default model
selection is shared with Settings and independent of the current chat's model.

The current Intern inspector mirrors `presentation::InternPanelTabs`: Overview,
Work, Threads and Drive, followed by closable issue,
document, History, subagent, PR and diff pages. History opens from the overflow
menu. Each Intern keeps its own navigation trail; open issue/document pages stay
mounted across tab switches to retain drafts. Linked PRs reuse the workspace
review surface with an explicit URL. Queued workers read `queuePosition` before
session status, and show a placeholder until their conversation exists.
Issue ownership (you, Intern or a thread), parent issue, completion criteria,
scope notes, questions and closing outcomes use the current protocol fields.
Custom pictures accept PNG/JPEG only, are center-cropped to 128px, and respect
the protocol's 96KiB data-URL cap, falling back to the saved mascot.
