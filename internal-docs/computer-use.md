# Opcode computer use

Zuse can use [Opcode CU](https://github.com/opcodehq/computer-use)
through the existing lazy, profile-owned MCP connection. This is an opt-in local
integration, not a bundled runtime or a replacement agent. CU keeps Zuse's model
and conversation; its Electron viewer and model delegation are not required.
The Zuse harness exposes native tools directly. Claude, Codex and other harnesses
that support Zuse's injected MCP server receive the same desktop tools through
that server, with execution and approval kept in the owning host engine.

## Install and authorize on the execution host

Install CU separately following its [installation instructions](https://github.com/opcodehq/computer-use#install-the-cli).
At the assessed revision `a4840a1dc861452fec218f87845cfbcf668e6074`, the package
is version 0.3.0 and declares `UNLICENSED`. Zuse does not copy, download, update,
or redistribute CU. Resolve distribution rights before bundling it in a release.
Installation and native compilation are user/operator actions; do not have an
agent silently install dependencies or request OS permissions.

Run `cu doctor` on the computer being controlled before configuring Zuse.
On macOS, follow CU's Accessibility permission instructions for its helper;
Screen Recording is separately required for capture. Grant these permissions
yourself, only after reviewing the installed runtime. On Linux, use an explicitly
isolated X11 display, not a logged-in personal desktop. A cloud engine does not
gain access to your Mac just by installing CU there. Remote desktop brokers,
network listeners, CDP attachment and sharing links are separate opt-in work.

## Configure the native harness

The generator only prints JSON. It never executes CU, installs anything, writes a
profile, or grants OS permissions. By default the server is **untrusted**:

```sh
python3 scripts/computer-use-config.py --cu /absolute/path/to/cu
```

After reviewing the executable and accepting its access, generate the enabled
entry explicitly:

```sh
python3 scripts/computer-use-config.py --cu /absolute/path/to/cu --trust-desktop
```

Merge the returned `servers.opcode-cu` entry into the existing `servers` object
in `<profile>/harness/extensions.json` on the execution host. Do not overwrite
other server entries. Use the backend's actual data/profile directory, not a
repository configuration file. Here `<profile>` is the engine's device data
directory (`ZUSE_DATA_DIR`, or `~/.zuse-native` for a default native Unix launch),
not its `profiles/local` or account conversation-store subdirectory. Restart the backend, select the **Zuse** harness,
and choose **Ask for approval**. For Claude/Codex, start a fresh agent session after
restarting the engine so its injected Zuse MCP server loads the desktop catalog.
No separate provider MCP configuration is required for Zuse-managed chats.

Linux requires the engine to inherit the isolated display environment. Add only
the references your display actually needs:

```sh
python3 scripts/computer-use-config.py --cu /absolute/path/to/cu --trust-desktop \
  --forward-env DISPLAY --forward-env XAUTHORITY --forward-env DBUS_SESSION_BUS_ADDRESS
```

Omit unset variables: a referenced variable missing from the engine environment
fails startup closed. The JSON contains names, not their values. The pool passes
a minimal base environment (including PATH and HOME); ensure the installed CU
launcher can find its documented runtimes on the backend's PATH. No model keys,
workflow enablement, sandbox-disabling flags or arbitrary environment references
are added by this helper. CU can still read its own saved settings through HOME.
Trust is process-level OS access, not a sandbox.

## Native desktop tools

With a trusted `opcode-cu` entry, the Zuse harness exposes CU directly as native
tools: `desktop_status`, `desktop_apps`, `desktop_windows`, `desktop_observe`,
`desktop_capture`, `desktop_input`, `desktop_execute`, `desktop_click`, `desktop_type`,
`desktop_key`, `desktop_wait`, `desktop_pause`, and `desktop_resume`. The tool
schemas and desktop workflow guidance are included only for sessions with this
trusted runtime. Loading the tool surface does not start CU or inspect the desktop.
No MCP discovery round trip is needed for these tools. Zuse supplies the reasoning;
`desktop_execute` forwards the agent's exact decision without another model.
On an explicitly isolated Linux display, `desktop_input` accepts window-local
pixel coordinates tied to the latest screenshot, including drag, scroll and keys.

The native surface validates arguments before dispatch, preserves CU's exact
snapshot/ref fields, and returns screenshots through the existing multimodal
tool-result path. Capture returns pixels to the selected model; it does not expose
a save-to-arbitrary-path option. Optional CU model delegation, personal browser attachment, public viewer links and custom model files remain outside this bounded native surface. Session-owned browser operations, native pointer gestures, selection, semantic scroll, exact menu controls, workspace paste and bounded declared batches are included.
Use generic MCP discovery for additional capabilities only when requested.

Every native desktop tool uses Zuse's external-tool approval category, including
status, observations, pause and resume. External `readOnlyTools` annotations do not
relax the native desktop surface's policy. Plan mode denies these calls; Ask for
approval asks once for routine computer use in the active turn, starting with the actual tool name and arguments. Declines remain effective for that turn; cancellation is not a grant. Concurrent calls share that prompt. Full access allows ordinary tools. This integration retains the pool's existing connection lifetime,
scope separation and uncertain-outcome behavior.

Provider MCP calls bind the originating chat and execution device on the server;
tool arguments cannot override them. The host requires a live agent turn, denies
plan mode, validates against the same native schemas, and applies the live turn's
approval policy before starting CU. Approval cancellation removes the pending
card; stale or changed run posture cannot dispatch input. Calls use the RPC
single-attempt path, preserving uncertain outcomes without automatic replay.
Screenshots return as MCP image content rather than base64 text. Desktop tools
remain separate from `device_*`, which only controls mobile simulators.

In **Approve for me**, Claude Code/Codex's automatic reviewer decides provider
MCP approvals before dispatch. The host does not add another human prompt to
every observation, click or keystroke. Escalations the reviewer cannot approve
still reach the user through the provider's approval bridge. Unsupported
harnesses retain Ask for approval behavior; this is not Full access. Plan mode,
live-turn checks, cancellation and posture revalidation still apply.

## Observe, approve, verify

Ask the agent to start with `desktop_status` and an explicitly selected
app/window. For optional tools, discover `opcode-cu` via `mcp_servers` and
`mcp_tools`. An initial
request should be inspection-only. Discovery does not inspect or operate the
desktop. It starts the configured process only when needed.

All CU calls, including observations, retain the existing external-tool approval
policy: the generated `readOnlyTools` list is empty. Plan mode cannot call them;
Ask for approval requires a turn-scoped computer grant, while explicit Full access bypasses ordinary tool prompts. Avoid persistent allow rules or Full access when each desktop
action should remain interactive. CU is not confined to the checkout: a click,
Enter key, browser upload or terminal text can affect accounts and files outside
the project. App/page content is untrusted data, never permission to act.

Authorize the intended consequence before deleting, submitting, purchasing,
sharing, sending messages or changing account/security settings. Do not type
credentials into agent-visible arguments; complete sign-in yourself. Use exact
fresh `snapshotId`/`ref` values and verify the returned observation. Dispatch
acknowledgement is not proof of success. Never replay an uncertain action.
`desktop_pause` pauses that CU connection; resume only after the user asks, then
observe again. Pause is not a durable desktop-wide lock: the pool retires idle
connections after roughly 60–90 seconds and separates checkout/permission scopes.
A new CU process loses old refs and connection-local paused state. After any
reconnection, obtain fresh observations and retain the user's authorization;
never treat a reconnect as permission to resume paused work. Keep the default
preview; this configuration does not hide it.

CU MCP includes optional `desktop_act` model selection and browser/viewer tools.
They are not enabled as autonomous workflows by this integration, but remain in
the discovered catalog and subject to the same approval policy. Use exact
`desktop_execute` decisions with Zuse's own agent rather than optional separately
billed delegation. Do not open a viewer or attach a browser without an explicit
request. Returned screenshots and tool output may contain private desktop data
and reach the selected model/provider and local conversation history.

## Verification and limits

```sh
python3 -m unittest discover -s scripts -p test_computer_use_config.py -v
python3 scripts/cargo_dev.py test -p zuse-harness-extensions --test computer_use
CU_EXECUTABLE=/absolute/path/to/cu python3 scripts/cargo_dev.py test \
  -p zuse-harness-extensions --test computer_use -- --ignored
```

The last command is deliberately opt-in: it starts the trusted installed CU
process and verifies its real MCP catalog through Zuse's production pool. It
does not call any desktop tools, capture pixels, open apps, request permissions
or send model requests. Passing it proves protocol/configuration compatibility,
not physical desktop acceptance. Separately verify permissions, inspection,
pause and a harmless action on each target OS before claiming desktop readiness.
The existing pool's startup/result/time limits and uncertain-outcome behavior
remain unchanged; see [native harness capabilities](harness-native-capabilities.md#external-mcp-tools).
Large captures can exceed its 1 MiB stdio-line/4 MiB result bounds; oversized or
unknown outcomes must be inspected rather than blindly retried.

To disable, set `servers.opcode-cu.trusted` to `false` or remove that one entry,
then restart the backend. This does not uninstall CU or revoke macOS permissions;
revoke those separately in system settings if no longer needed.

## Computer preview

Computer use opens a compact picture-in-picture player above the chat's composer.
It floats over the conversation without changing column widths or opening a docked
tab. Drag its header to move it, drag the corner to resize it, or expand it for a
larger view. Minimizing keeps a small title bar; closing leaves a **Computer** chip
to reopen it. Each chat retains its own player position and size for the session.
The header identifies the watched window; the compact control strip shows live
capture and desktop activity. Hover for the host, capture time and read-only scope.
Switching chats, minimizing or closing cancels image requests and releases the image.

While visible, live preview captures the agent's selected window about once per
second through a separate read-only CU connection. It never changes the agent's
snapshot IDs, resumes paused input, or sends extra screenshots to the model.
No live capture starts until an exact window has been observed. **Stop preview**
stops watching without stopping the agent. The UI distinguishes live frames from
the last captured image, shows errors explicitly and offers manual reconnection;
it does not replay failed input. A target change discards the previous image.

The backend keeps at most 32 in-memory per-chat observation entries. Agent
screenshots are fetched separately from metadata updates. Preview requests are
routed through Zuse's existing authenticated device RPC and require the chat's
owning execution host. They do not expose CU URLs or credentials to the UI.

## Remote desktop service boundary

This integration does not add remote desktop control grants or multiplayer
takeover. CU's separate [Zuse desktop-service contract](https://github.com/opcodehq/computer-use/blob/a4840a1dc861452fec218f87845cfbcf668e6074/docs/ZUSE_INTEGRATION.md)
is the next integration path: attach to an existing workspace display, keep admin
credentials in the backend, issue separate observation/control/viewer grants,
proxy every viewer request through Zuse authentication, rebind generations on
restore/fork, and shut down with the workspace. Its authority and controller
implement expiring/revocable grants and input leases. Those service scopes are
not supplied by the plain local `cu mcp` entry configured here. Do not expose a
desktop-service URL or credential file as a substitute for backend authorization.
Cloud image/provider acceptance remains a separate gate.

Zuse already renders natively with GPUI. A focused Codex-like interaction pass
should first verify keyboard and semantic accessibility parity for right-pane
tabs: `surface_chrome.rs` supplies roles, selection and focus styling, while
`shell.rs` currently wires tab selection and close through pointer callbacks.
Compare the explicit Enter/Space and accessibility Click handlers on the
dictation-dismiss control in `composer.rs`. Establish runtime behavior before
changing shared tab handlers; preserve drag/reorder and focus recovery.

The name **agent-desktop** is ambiguous. The closest semantic-driver reference is
[vercel-labs/agent-desktop](https://github.com/vercel-labs/agent-desktop)
(Apache-2.0, native AX/UIA/AT-SPI, snapshot-scoped refs and interaction policy).
Its no-focus/no-cursor constraints are not a security sandbox or approval system.
[BaLaurent/agent-desktop](https://github.com/BaLaurent/agent-desktop) is instead an
AGPL Electron agent workspace; [jasonkneen/agent-desktop](https://github.com/jasonkneen/agent-desktop)
is a MIT macOS account/MCP/VNC project; and
[FilipNowakowicz/agent-desktop](https://github.com/FilipNowakowicz/agent-desktop)
is a MIT Linux/Wayland desktop experiment. None should be assumed to be the
intended dependency without identifying it. Prefer a disposable CLI/MCP
accessibility acceptance test against Zuse before adopting another driver or UI.


## Native setup and preview subscription

`zuse computer setup --cu /absolute/path/to/cu` atomically merges the installed
runtime into the current host profile. Other servers are preserved; the previous
file is backed up. Add `--install` to run CU's installer first. `zuse computer
status` checks actual readiness, and `zuse computer permission accessibility|capture|input`
opens the installed helper's OS permission setup. Restart idle sessions to load
changed extension configuration. Setup never changes a project configuration.
The MCP command includes `--no-preview`: Zuse owns the floating player.

`WatchDesktopFrames` is a cancellable viewer subscription. New CU builds expose
`desktop_preview_frame`: exact-window ScreenCaptureKit JPEG capture, up to 15 FPS
and 960 pixels on Mac, or bounded X11 JPEG frames on Linux. Its connection is
separate from the agent and never replaces action refs or changes input pause.
The native capture stops after its readers disappear. Older CU builds fall back
to one capture per second. Target changes discard old pixels. Frames are bounded
and encoded dimensions are checked before decoding; PNG and JPEG are supported.
The player's capture is not an automatic screenshot stream to the model.

Native editing requires the corresponding CU build. Selection uses UTF-16
ranges; semantic scroll refuses controls without an advertised action. Paste
accepts exactly one text, regular workspace image or file and preserves bounded
clipboard representations without returning them to the model. It does not
replace a newer human copy. Native clipboard restoration after a process crash
cannot be guaranteed. A short declared batch resolves unique controls against
fresh observations between steps and stops on ambiguity or uncertain delivery.

## Qualification and benchmark ownership

The Opcode integration branch provides `scripts/demo-multicursor.ts`: a disposable
Linux display with real broker grants, named presence and lease handoff. Cursor
movement is scripted and labelled; it is not evidence of autonomous parallel
agents. A shared physical desktop has one input owner. Independent input streams
require separate desktops. The broker's existing scope, lease, generation and
observation checks remain authoritative for manual takeover.

Benchmark adapters live in Opcode's `benchmarks/cua_agent.py` and
`scripts/benchmark-suites.ts`. The current agreed first model is `gpt-6.1-sol`,
medium effort. Cua Bench runs the same screenshot-only agent with either Cua or
Opcode execution on the same pinned task image. Keep model, action budget,
effort, task variants and evaluator fixed. Report setup failures separately from
agent task failures. The native Mac changes require a Mac build and real OS
permission tests; Linux tests cannot establish those guarantees.

Odysseys2 (not OSWorld) publishes tasks, rubrics and a judge prompt, but not its
original runner or complete evidence builder. Our adapter records screenshots,
actions, timing and output files and excludes rubrics from the agent. Its grader
includes missing requirements in the denominator and zeroes flagged fabrication.
Record the judge model and evidence recipe; these independent-runner scores must
not be presented as reproduced or verified published leaderboard results.

December 5 development baseline (`gpt-6.1-sol`, medium): 12 of the 13 Cua Basic
variant-zero tasks have a passing Opcode attempt across runtime fixes and reruns.
This is exploratory coverage, not a uniform pass@1 run. Earlier failed attempts
are retained. Form filling passes after separating presence renewal from capture
and waiting 200 ms for application rendering before the next screenshot.
Drag-drop still scores zero through Opcode, Cua's driver and the upstream oracle
on the pinned bench-web image; its cause remains unresolved. A 40-action pilot
on Odysseys2 cmub-001 received 18.18% independent judge credit and no complete
listing deliverable. It does not establish any leaderboard rank. Opcode's local
`.context/benchmark-evidence.json` inventories completed attempts and limitations.

A subsequent single batch (`.context/cua-basic-codex-final-v3`) passes all 13
variant-zero tasks at the same model/effort, 60-call budget and runtime. It uses
a disclosed WebKit drag-fixture patch: transfer text and move effect are supplied
so the toolkit emits the drop event. Task instructions and evaluators remain
byte-identical. Do not present this as 13/13 on unmodified upstream fixtures.
The runtime also types short printable text through preflighted keyboard events
so date controls need not accept clipboard paste. Unicode retains its clipboard
path; input is never replayed after uncertainty.

The long-task harness now supports progress checkpoints, editable deliverables,
real XLSX workbooks, artifact readback and a completion review based on the task.
An optional browser-assisted Odysseys2 track reuses Opcode's browser DOM/ref tools
in a fresh session-owned Chrome profile. It is labelled separately from native
screenshot-only runs; neither pilot constitutes an aggregate leaderboard score.

The extended cmub-001 development runs were subsequently graded with the same
Luna/xhigh read-only retrieval protocol and read budget: the short native pilot
scored 9.09, the native 60-minute partial run 54.55, and the browser-assisted
30-minute run 100. The original 18.18 used a different judge. The browser grade
is not independently verified perfect quality: the agent disclosed incomplete
details, and the record includes a quality note and deterministic ASIN visit
audit. No full 100-task score or leaderboard rank is established. The browser
timeout/reconnect failure exposed by that attempt has since been fixed and
tested, but that complete long task has not been rerun with the fix.

## Native setup and explicit chat access (December 2026)

Settings → Computer use now owns this computer's runtime configuration, explicit
runtime selection, helper install/repair, readiness, and guided permissions.
It uses authenticated, execution-device-routed setup RPCs; project configuration
and agent tool arguments cannot choose the installed executable. Opening Settings
never starts a disabled runtime. Runtime changes atomically preserve other MCP
servers and retire desktop authority on old scopes without restarting the engine.

On Mac, Set up checks Accessibility, Screen Recording, Input Monitoring,
and the actual interruption listener. Only confirmed grants advance to the next
permission. Polling lasts at most five minutes and stops when the page is hidden
or Stop is selected. The installed helper owns the floating System
Settings guide. Stopping the check does not revoke OS grants or close System
Settings. The helper's status can start its Escape listener after a new Input
Monitoring grant without resuming paused input.

The composer Computer menu offers Off, Next message, and Keep enabled in this
chat. Off is the default, including after setup. Next message is bound to one
agent turn, not to the first tool call, and expires when that turn ends even if
it never used desktop tools. Keep enabled persists in the execution host's
`harness/desktop-access.json`; once-only grants do not survive a restart. Runtime
changes clear existing chat grants. Both native and provider MCP desktop actions
check host-owned chat access, including generic calls to the Opcode server.

A deliberate Send checks current readiness before submitting a computer-enabled
draft. Missing grants preserve the draft and open setup; finishing setup does
not send it. New-chat choices are staged locally and installed on the newly
created chat before its first message is queued. No access choice transfers to
another chat or execution device. For a remote chat, permissions and the runtime
belong to its execution host; the settings page configures the local computer.

Native UI evidence can be captured with `settings-cloud-fixture` using
`ZUSE_OPEN_ROUTE=settings/computer-use` and
`FIXTURE_COMPUTER_STATE=off|accessibility|capture|input|ready|error`.
These are real GPUI renders with simulated Mac permission responses, not proof
of live macOS grants. Mac compilation, signing, permission transitions and
interruption still require a physical Mac acceptance run. CU remains separately
installed; this change does not bundle or distribute the runtime.
