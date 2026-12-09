# Local team workspace acceptance

Run from a Linux checkout with Cargo, Bun, OpenSSL, Git, GitHub CLI, PostgreSQL server and client tools, Node.js, Chrome, and `agent-browser`. The launcher builds the API, worker, guest, CLI and GPUI browser app from the checkout. It creates `zuse_team_live` in the workspace cluster on port 55439 and applies the managed, optional billing and workspace automation migrations. Set `ZUSE_LOCAL_GH_BINARY` if the installed GitHub CLI executable differs from the one on PATH.

```sh
python3 scripts/acceptance/team-live/launch.py
```

Use `--no-build` with the fixture-enabled binaries and browser bundle already built. Use `--api-only` for API and worker checks. Stop the launcher with Ctrl-C. It shuts down the processes it started and leaves the local PostgreSQL cluster available for inspecting the results. Run `python3 scripts/acceptance/team-live/database.py --compare` to compare an empty bootstrap with an upgrade from the current local `origin/main` ref.

The launcher reuses its PostgreSQL database and fake directory state. It skips fixture accounts deleted by the account closure tests. A new disposable checkout supplies a new set of accounts. Cloud computers are tracked in the worker's memory, so use a new cloud chat to allocate a process after restarting the worker.

All service URLs use 127.0.0.1. The API binary built with `local-acceptance` requires a loopback listener and the dedicated local database. The CLI uses the companion feature for its directory origin. The launcher builds a fresh environment for the services. Run it in a disposable VM with synthetic repositories and prompts. The computer provider executes the real guest as the local user and gives each instance its own data, home and checkout directories. The local signing key certifies the command-admission receipt for the actual guest binary and the managed GitHub CLI installed by the launcher. The signed report and its key live under the gitignored test state.

| Port | Process |
| --- | --- |
| 55439 | PostgreSQL |
| 18540 | Cloud API |
| 18541 | Fixture services |
| 18550–18555 | Browser engines for Alice, Bruno, Chen, Dana, Eli and Fay |
| 18560–18565 | CLI engine RPC for those profiles |

The directory starts with Alice as owner, Chen as billing, Dana as developer and Eli as admin. Use the API invite check to invite Bruno as a member. The local directory accepts the invitation on Bruno's behalf. Fay starts with no workspace membership for the desktop invitation flow. The remaining checks use the real cloud API. Alice and Bruno have separately enrolled connector profiles.

```sh
python3 scripts/acceptance/team-live/checks.py invite
python3 scripts/acceptance/team-live/checks.py membership
python3 scripts/acceptance/team-live/checks.py billing
python3 scripts/acceptance/team-live/checks.py defaults
node scripts/acceptance/team-live/browser.mjs
```

The billing check simulates checkout plus signed subscription and invoice deliveries. The fake model can return a usage-limit error once per fixture connection for a prompt containing `live-limit-once`. The custom plugin endpoint is `http://127.0.0.1:18541/plugin/mcp`. Its OAuth page offers Alice and Bruno. Fixture source repositories use the local Git transport and the fixture services log records attempted pushes and their synthetic credentials.

At the end of a metering run, leave the launcher running and run `python3 scripts/acceptance/team-live/launch.py --settle`. The fixture reports elapsed guest process time at the moment of sampling. The real billing worker settles that time using a simulated end of day for this database. Reports with an unknown guest exit are incomplete. Use a fresh database for another metering scenario on the same UTC day because the worker deduplicates settled machine windows.

The browser driver uses the repository acceptance harness. Pass a JSON file with ordered steps as the first argument, followed by optional names to limit the run to selected people. Each step names a `person` and may include `click` coordinates, `press`, `type`, `scroll` as coordinates and vertical distance, `viewport` as width and height, `wait` in milliseconds, or `shot`. Capture the scene before choosing canvas coordinates. Browser owner links and stack logs live under `.context/live-test-1208/`. Screenshots are written to `shots/`. Keep the browser owner links private to the VM.

## Native Linux desktop

Start the same loopback stack with `launch.py --api-only` or use the running team stack. Use a checkout with the native Linux build dependencies in [Development](../../../internal-docs/development.md), Xvfb, ImageMagick and Python Xlib.

For a fresh run alongside an existing stack, set `ZUSE_TEAM_LIVE_DATABASE=zuse_team_live_desktop`, `ZUSE_TEAM_LIVE_STATE=.context/team-live-desktop-stack`, and `ZUSE_TEAM_LIVE_PORT=18740` in the shell for both the stack and the desktop launcher. The fixture keeps the database separate and derives its loopback service ports from that base port.

```sh
CARGO_TARGET_DIR="$PWD/.context/native-typecheck-target" \
  cargo build --locked -p zuse --features zuse-engine/local-acceptance,zuse-engine/test-support
python3 scripts/acceptance/team-live/desktop.py alice bruno chen dana eli
```

The plugin client’s `test-support` feature allows the local HTTP endpoint at `127.0.0.1`. The launcher starts one Xvfb display and one native application profile per person. Keep it and the stack launcher running while driving the windows. `--binary`, `--state`, and `--ipc-port` select an alternate build, profile root, and first loopback IPC port. Each run records its displays and ports in `desktops.json`. The profile directories contain fixture sign-in material and belong in the disposable workspace.

```json
[
  {"person": "alice", "shot": "alice-start.png"},
  {"person": "alice", "press": "Control+Alt+w", "shot": "alice-switcher.png"},
  {"person": "bruno", "click": [110, 250], "wait": 1000, "shot": "bruno-chat.png"}
]
```

```sh
python3 scripts/acceptance/team-live/desktop-driver.py steps.json
```

The driver accepts `move` and `click` as window coordinates, `press` as an X key name or chord, `type` as text available on the X keyboard mapping, and `scroll` as coordinates and signed wheel ticks. `wait` is in milliseconds. It captures each named PNG in `.context/live-test-1208/desktop/` by default. Set `--desktops` to the manifest of an alternate launcher and `--output` to a separate screenshot directory.
