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
| 18543 | The counting link to PostgreSQL, for the API |
| 18550–18555 | Browser engines for Alice, Bruno, Chen, Dana, Eli and Fay |
| 18560–18565 | CLI engine RPC for those profiles |

The directory starts with Alice as owner, Chen as billing, Dana as developer and Eli as admin. Use the API invite check to invite Bruno as a member. The local directory accepts the invitation on Bruno's behalf. Fay starts with no workspace membership for the desktop invitation flow. The remaining checks use the real cloud API. Alice and Bruno have separately enrolled connector profiles.

```sh
python3 scripts/acceptance/team-live/checks.py invite
python3 scripts/acceptance/team-live/checks.py membership
python3 scripts/acceptance/team-live/checks.py billing
python3 scripts/acceptance/team-live/checks.py defaults
```

The billing check simulates checkout plus signed subscription and invoice deliveries. The fake model can return a usage-limit error once per fixture connection for a prompt containing `live-limit-once`. The custom plugin endpoint is `http://127.0.0.1:18541/plugin/mcp`. Its OAuth page offers Alice and Bruno. Fixture source repositories use the local Git transport and the fixture services log records attempted pushes and their synthetic credentials.

At the end of a metering run, leave the launcher running and run `python3 scripts/acceptance/team-live/launch.py --settle`. The fixture reports elapsed guest process time at the moment of sampling. The real billing worker settles that time using a simulated end of day for this database. Reports with an unknown guest exit are incomplete. Use a fresh database for another metering scenario on the same UTC day because the worker deduplicates settled machine windows.

## The desktop gate's flows on this stack

`scripts/fast-flows.sh [flows]` builds the stack and the gate's tests, starts the stack, seeds Alice (a plan, a connected agent, a Cloud project and the fixture chat app, personally; a plan, an agent and a project in the team) and runs the desktop release gate's flows against it, one test per flow, with a result and a wall time each. The `Fast flows` workflow runs all of them on every merge to main, and on a pull request that changes Cloud, Interns, sending a message, the server or the flows themselves (`gh workflow run fast-flows.yml --ref <branch>` for any other).

The flows are the staging gate's own code (`crates/ui/src/shell/release_gate`). What differs between the two targets is described by `Target` there: `flows.py` writes the local one. Flows 18-24 and 28 need the fault switches in `faults.py` or the scripted model, which only this stack has:

| Flow | Switch | What it covers |
| --- | --- | --- |
| 18 | `fault kill-runtime <workspace>` | The runtime is killed under a turn that has acted (its `sleep 600` call shows) and its supervisor brings it back. The interrupted message is not run again by itself: it shows with Retry. The message sent meanwhile is answered and the chat goes idle; Retry then runs the interrupted one once more, as attempt 2. The kill waits `ZUSE_FAULT_KILL_AFTER` seconds (default 0) |
| 19 | `fault model error`, `stall`, `keepalive` | A credit model fails or goes silent. Once: it is asked again, unseen. Twice: the turn ends saying so and Retry gets the reply |
| 20 | none | An image sent to a text-only model |
| 21 | `fault drop-connection <seconds>` | `link.py`, a proxy in front of the API, cuts only the desktop's connections mid-turn (Linux) |
| 22 | `fault kill-starting arm` | The next new computer's runtime is killed as its chat becomes ready, before anything else is saved (KILL-13) |
| 23 | none | The built-in agent asks a question, a person clicks an option, and the scripted model repeats the option it was given |
| 24 | none | An Intern starts two threads at once, each on the model it named, one of them the scripted model |
| 25 | `fault pause-runtime`, `resume-runtime <workspace>`, `drop-connection` | Stop, then a message in the same chat. One stopped while the app can't reach the server is back in the composer. The runtime stands still (SIGSTOP) while a message is sent and stopped, so it can't have taken it up: it stays with Retry, nothing shows as working, and the next message runs and is stopped by its own Stop, in a chat and with an Intern |
| 27 | `fault heavy-account <workspace>`, `database-sent` | The database sends the API little for one person: the app idle for a minute, opened again with a chat, and one message, on an account as large as a year of use. `database_link.py`, between the API and PostgreSQL, counts the bytes per statement, and a budget that breaks names the statements |
| 28 | `fault model slow`, `fault slow-answer <text>` | Stop in the middle of a long answer on credits: the model's request is cut and only what was written until then is charged |

Splitting the flows up:

```sh
scripts/fast-flows.sh                            # every flow, one after the other
scripts/fast-flows.sh 2 7 15-disk                # these flows
ZUSE_FAST_FLOWS_STACKS=4 scripts/fast-flows.sh   # over four stacks on this machine
scripts/fast-flows.sh --part 1/3                 # the first of three shares
```

With several stacks, stack `i` (from 0) has its own ports (18540 + 100 × i), database (`zuse_team_live_stack<i>`) and state folder (`stack-<i>`); they share the PostgreSQL server and the binaries. On Linux the API itself listens on the stack's first port plus 2, behind `link.py`. Four stacks on a four-CPU runner made flow 7 fail and most others at least twice as slow, so CI uses three runners with two stacks each.

A number followed by `-disk` runs that flow on computers that sleep without their memory. `flows.py` lists the product defects a flow is known to hit here (`KNOWN_FAILURES`): those rows read **known failure** with a reference, and the run fails if such a flow fails elsewhere or starts to pass.

**A pass here is a script-level check. Never report it as "verified".** What this stack covers and what only staging does:

| Runs here | Only on staging |
| --- | --- |
| The real desktop shell and engine, headless, signed in with sync off | The real app on screen, driven by a person, with screenshots |
| The real API, workers and database migrations | The deployed server, its proxy and its configuration |
| The real cloud runtime under the real supervisor, as local processes; sleep freezes or stops them | Real provider machines: allocation, sleep, wake and their timing |
| Runtime restart after a kill; the desktop's connection dropping mid-turn | Base images, and in-place runtime updates on a real computer |
| A scripted agent CLI and scripted credit models, with stalls and errors on demand | Real agent CLIs, real model providers and real model behaviour |
| Signed chat-app events against a fixture chat app | Real Slack |

Waits on a silent model are divided by `ZUSE_LOCAL_MODEL_WAIT_DIVISOR` (default 20) in builds with `local-acceptance`, so a stall shows in seconds.

## Native Linux desktop

Start the same loopback stack with `launch.py --api-only` or use the running team stack. Use a checkout with the native Linux build dependencies in [Development](../../../internal-docs/development.md), Xvfb, ImageMagick and Python Xlib.

For a fresh run alongside an existing stack, set `ZUSE_TEAM_LIVE_DATABASE=zuse_team_live_desktop`, `ZUSE_TEAM_LIVE_STATE=.context/team-live-desktop-stack`, and `ZUSE_TEAM_LIVE_PORT=18740` in the shell for both the stack and the desktop launcher. The fixture keeps the database separate and derives its loopback service ports from that base port.

```sh
CARGO_TARGET_DIR="$PWD/.context/native-typecheck-target" \
  cargo build --locked -p zuse --features zuse-engine/local-acceptance,zuse-engine/test-support
python3 scripts/acceptance/team-live/desktop.py alice bruno chen dana eli
```

The plugin client’s `test-support` feature allows the local HTTP endpoint at `127.0.0.1`. The launcher starts one Xvfb display and one native application profile per person. Keep it and the stack launcher running while driving the windows. `--binary`, `--state`, and `--ipc-port` select an alternate build, profile root, and first loopback IPC port. Each run records its displays and ports in `desktops.json`. The profile directories contain fixture sign-in material and belong in the disposable workspace.

Drive the windows with any X automation tool (for example `xdotool`) against the displays listed in `desktops.json`.
