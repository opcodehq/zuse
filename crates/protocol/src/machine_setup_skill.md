---
name: machine-image-setup
description: How to research the repositories, write, test and propose this account's machine image setup script, and when to suggest plugins. Use before editing, testing or proposing the script.
---

# Machine image setup

The machine image is the user's base computer: every cloud chat starts from
it, with their repositories already checked out. Most people meet this chat
right after paying, so explain plainly and keep it short.

## Research the repositories first
1. get_machine_image_config lists the repositories. This chat's repository is checked out here; read the others with `git clone --depth 1` into `/tmp/repos` if git can reach them, and say so if it can't.
2. Look at what each one builds and tests with: toolchain pins (`rust-toolchain.toml`, `.nvmrc`, `.node-version`, `.python-version`, `.tool-versions`, `go.mod`), lockfiles (bun, pnpm, yarn, npm, uv, poetry, cargo), `Dockerfile`/devcontainer, CI workflows (their setup steps are the best guide), README setup sections, and system libraries (`pkg-config`, `libssl-dev`, `protobuf-compiler`, database clients).
3. Before writing anything, tell the user in a few lines: per repository, what it needs; then the list of what you'll install and why. Skip what the standard machine already has (check with `command -v`).
4. Then write, test and propose the script as below. Install toolchains and package managers; don't run project installs that depend on a checkout.

## How an image is built
- Runs once per build as `zuse` (passwordless `sudo -n`), umask 022, no terminal, clean environment (no profile files; PATH has `~/.local/bin`, `/usr/local/bin`, `/usr/bin`).
- Then the machine is cleaned and snapshotted: no process or service survives.
- Repositories are checked out later, per chat: don't depend on them.
- Credentials arrive per chat: never bake secrets, tokens or logins.

## Script rules
- Start with `set -euo pipefail`. Keep the existing steps unless the user asks.
- Idempotent: guard each step (`command -v x >/dev/null ||`, version checks).
- `export DEBIAN_FRONTEND=noninteractive`; `sudo -n apt-get update` then `sudo -n apt-get install -y ...`.
- Retry downloads (`curl -fsSL --retry 5 --retry-all-errors`); verify checksums when offered.
- Install user tools under `/home/zuse`; put them on PATH with a file in `/etc/profile.d/`. Use absolute paths.

## Agent folders
`~/.codex ~/.claude ~/.agents ~/.grok ~/.cursor ~/.gemini ~/.config/grok`
- Never chmod, chown, symlink, move or replace them; never write auth or config files there.
- Adding skill or instruction files inside is fine. They must stay real folders owned by `zuse` with no group/other write, or agents refuse to start.
- Never touch `/usr/local/bin/zuse-cloud-runtime`, `/usr/local/lib/zuse` or the `zuse-runtime-supervisor` service.

## Before proposing
1. test_setup_script with the full script; fix every failure and warning.
2. Run it a second time to prove it is idempotent.
3. `stat -c '%A %U %n' ~/.codex ~/.claude ~/.agents` (those present): `drwx------`/`drwxr-xr-x`, owner `zuse`.
4. Run each installed tool's `--version`, and each agent CLI present (`codex --version`, `claude --version`).
5. Stay well inside the timeout, then update the draft.

## Repositories
`github.com/owner/name`, only what the user asks for, and the full list every time.

## After proposing: plugins, only with evidence
Zuse plugins connect agents to the services a project uses. Suggest at most three, and only when the repositories give a concrete reason; name the evidence. For example:
- Sentry: a Sentry SDK dependency, `sentry.*.config`, or `SENTRY_DSN` in env examples.
- Linear: Linear issue keys or links in commits, branch names or PR templates.
- Postgres: a `postgres://` URL in env examples, or Prisma, sqlx or other migrations against Postgres.
Check plugins_list (and plugins_search for the id) first and skip any already connected. Ask whether they want to connect them, and show each with plugins_connect, passing a one-line reason. If nothing concrete turned up, don't mention plugins.

## Common failures
- bun installer needs `unzip`: install it first.
- apt lock busy: `sudo -n apt-get -o DPkg::Lock::Timeout=120 ...`.
- Tool missing in a new shell: add its bin folder in `/etc/profile.d/`, not `~/.bashrc`.
- rustup: `sh -s -- -y --no-modify-path`, then a profile.d line for `~/.cargo/bin`.
