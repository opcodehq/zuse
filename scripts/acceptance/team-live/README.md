# Local team workspace acceptance

Run from a Linux checkout with Cargo, Bun, OpenSSL, Git, PostgreSQL server and client tools, Node.js, and Chrome. The launcher builds the API, worker, guest and CLI from the checkout. It also runs the standard browser build. It creates `zuse_team_live` in the workspace cluster on port 55439 and applies the managed, optional billing and workspace automation migrations.

```sh
python3 scripts/acceptance/team-live/launch.py
```

Use `--no-build` with the fixture-enabled binaries and browser bundle already built. Use `--api-only` for API and worker checks. Stop the launcher with Ctrl-C. It shuts down the processes it started and leaves the local PostgreSQL cluster available for inspecting the results. Run `python3 scripts/acceptance/team-live/database.py --compare` to compare an empty bootstrap with an upgrade from the current local `origin/main` ref.

The launcher reuses its PostgreSQL database and fake directory state. It skips fixture accounts deleted by the account closure tests. A new disposable checkout supplies a new set of accounts. Cloud computers are tracked in the worker's memory, so use a new cloud chat to allocate a process after restarting the worker.

All service URLs use 127.0.0.1. The API binary built with `local-acceptance` requires a loopback listener and the dedicated local database. The CLI uses the companion feature for its directory origin. The launcher builds a fresh environment for the services and does not read deployment credentials. Run it in a disposable VM with synthetic repositories and prompts. The computer provider executes the real guest as the local user and gives each instance its own data, home and checkout directories.

| Port | Process |
| --- | --- |
| 55439 | PostgreSQL |
| 18540 | Cloud API |
| 18541 | Fixture services |
| 18550–18554 | Browser engines for Alice, Bruno, Chen, Dana and Eli |
| 18560–18564 | CLI engine RPC for those profiles |

The directory starts with Alice as owner, Chen as billing, Dana as developer and Eli as admin. Use the API invite check to invite Bruno as a member. The local directory accepts the invitation on Bruno's behalf. The remaining checks use the real cloud API. Alice and Bruno have separately enrolled connector profiles.

```sh
python3 scripts/acceptance/team-live/checks.py invite
python3 scripts/acceptance/team-live/checks.py membership
python3 scripts/acceptance/team-live/checks.py billing
python3 scripts/acceptance/team-live/checks.py defaults
npm install --prefix .context/live-test-1208/playwright --no-audit --no-fund playwright-core
node scripts/acceptance/team-live/browser.mjs
```

The billing check simulates checkout plus signed subscription and invoice deliveries. The fake model can return a usage-limit error once per fixture connection for a prompt containing `live-limit-once`. The custom plugin endpoint is `http://127.0.0.1:18541/plugin/mcp`. Its OAuth page offers Alice and Bruno. Fixture source repositories use the local Git transport and the fixture services log records attempted pushes and their synthetic credentials.

At the end of a metering run, leave the launcher running and run `python3 scripts/acceptance/team-live/launch.py --settle`. The fixture reports elapsed guest process time at the moment of sampling. The real billing worker settles that time using a simulated end of day for this database. Reports with an unknown guest exit are incomplete. Use a fresh database for another metering scenario on the same UTC day because the worker deduplicates settled machine windows.

The browser driver accepts a JSON file of ordered steps. Each step names a `person` and may include `clickRole` as a role and accessible-name pair, `clickText`, `clickPoint`, `press`, `type`, `expectText`, `colorScheme`, `wait` in milliseconds or `shot`. Browser owner links and stack logs live under `.context/live-test-1208/`. Screenshots are written to `shots/`. Keep the browser owner links private to the VM.
