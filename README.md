<p align="center">
  <a href="https://www.zuse.sh">
    <img src="./.github/readme/icon.png" width="80" height="80" alt="Zuse logo" />
  </a>
</p>

<h1 align="center">Zuse</h1>

<p align="center">Open-source AI interns and parallel coding-agent workspace — isolated Git worktrees, centralized diff review, and shared team memory.</p>

<p align="center">
  <a href="https://www.zuse.sh/download"><strong>Download</strong></a> ·
  <a href="https://docs.zuse.sh/start">Docs</a> ·
  <a href="https://www.zuse.sh/pricing">Pricing</a> ·
  <a href="https://www.zuse.sh/blog">Blog</a> ·
  <a href="https://discord.gg/wzTGEwnDX2">Discord</a> ·
  <a href="https://x.com/zuse_sh">X</a>
</p>

<p align="center">
  <a href="https://github.com/opcodehq/zuse/releases/latest"><img src="https://img.shields.io/github/v/release/opcodehq/zuse?label=release&color=555" alt="Latest release" /></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-555" alt="License: AGPL-3.0" /></a>
  <img src="https://img.shields.io/badge/macOS%20%7C%20Windows%20%7C%20Linux-555" alt="Platforms: macOS, Windows and Linux" />
  <a href="https://github.com/opcodehq/zuse/stargazers"><img src="https://img.shields.io/github/stars/opcodehq/zuse?style=flat&color=555" alt="GitHub stars" /></a>
</p>

<p align="center">
  <a href="https://www.zuse.sh">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/hero-dark.webp" />
      <img src="./.github/readme/hero-light.webp" width="100%" alt="The Zuse desktop app with projects and parallel agent chats in the sidebar, next to the Zuse phone app reviewing a branch" />
    </picture>
  </a>
</p>

Zuse gives your engineering team open-source **AI Interns** — persistent coordinators you can brief in Slack, Linear, GitHub, or the Zuse app — alongside a parallel coding-agent workspace for Claude Code, Codex, Cursor, OpenCode, and Gemini CLI. Run multiple coding agents side by side in isolated **Git worktrees** (or hosted cloud computers), carry shared context across providers when an agent hits a usage limit, share workspace-wide **team memory** (`TEAM.md`, `knowledge/`, `decisions/`), and inspect every change in one **centralized diff review** before opening a pull request.

## What you get

- **AI Interns for your team.** Persistent coordinators that take tickets from Slack, Linear, GitHub, or schedules, split goals into worker threads, and ping you only when they need a decision.
- **Shared team memory.** Tell one Intern a team convention, architecture detail, or deployment rule and every Intern in the workspace knows it — backed by versioned `TEAM.md`, `knowledge/`, and `decisions/` files with optimistic locking.
- **Parallel agents without collisions.** Every chat can get its own worktree and branch. A setup action prepares each new checkout, and archiving a merged chat cleans it up.
- **Your agents, your subscriptions.** Zuse drives the agent CLIs you have installed and signed in to. It never resells or marks up tokens.
- **Switch agents mid-task.** Hit a usage limit? Continue in another agent with the plan, transcript and changed files.
- **Review before it ships.** See every changed file and diff, leave line comments for the agent, choose what to commit, push and open the pull request.
- **Local or cloud.** Work on your machine, or run a chat on a fresh cloud computer that keeps going with your laptop closed.
- **Open source.** AGPL-3.0, built in Rust. Read it, run it yourself, send a patch.

## Install

[Download Zuse](https://www.zuse.sh/download) for your computer, or pick a file from the [latest release](https://github.com/opcodehq/zuse/releases/latest):

| Platform | Download |
| --- | --- |
| macOS (Apple silicon and Intel) | Signed and notarized DMG. Drag **Zuse** into **Applications**. |
| Windows x64 | Setup EXE (per-user, no admin rights) or portable ZIP. Builds aren't code-signed yet, so SmartScreen asks once. |
| Linux x64 and ARM64 | DEB or RPM, or the terminal installer below. |

Install on Linux for the current user, without `sudo`:

```sh
(
  set -e
  installer=$(mktemp)
  trap 'rm -f "$installer"' EXIT
  curl -fsSL https://github.com/opcodehq/zuse/releases/latest/download/install.sh -o "$installer"
  sh "$installer"
)
```

The installer needs Python 3.11+ and verifies checksums. Open Zuse from your app launcher, or run `zuse app`. Every release includes a `SHA256SUMS` file. [Installation](https://docs.zuse.sh/start/install) covers requirements, headless servers and uninstalling.

### Connect an agent

Zuse needs at least one agent installed and signed in on the computer. For example, install [Claude Code](https://code.claude.com) and run `claude auth login`, or install the [Codex CLI](https://learn.chatgpt.com/docs/codex/cli) and run `codex login`. First-run setup finds the agents you have, and **Settings → Providers & accounts** can install the rest.

## Features

### AI Interns and shared team memory

Create an Intern for a standing responsibility — triaging PRs, handling Slack mentions, running weekly maintenance, or shipping tickets from Linear and GitHub. Each Intern tracks its own issues, delegates repository edits to isolated worker threads, and maintains versioned notes alongside **shared team memory** (`TEAM.md`, `knowledge/<topic>.md`, and `decisions/<key>.md`) that is automatically available to every Intern in the workspace. [Interns and shared team memory](https://docs.zuse.sh/composer/interns)

### Run agents in parallel

<a href="https://docs.zuse.sh/how-to/local-parallel-worktrees">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/parallel-dark.webp" />
    <img src="./.github/readme/parallel-light.webp" width="100%" alt="Four chats in the Zuse sidebar, each working on its own branch with a different agent, while Codex migrates billing code in one of them" />
  </picture>
</a>

Choose **Worktree** before the first message and the chat gets a fresh checkout from the remote default branch, on its own `zuse/…` branch. Start another chat for the next task. Conversation tabs inside a chat share its checkout, which suits a second agent's review. Agents can also split a plan into several chats themselves. [Parallel worktrees](https://docs.zuse.sh/how-to/local-parallel-worktrees) · [Run multiple Claude Code agents in parallel](https://www.zuse.sh/blog/run-multiple-claude-code-agents-in-parallel)

### Hand off between agents

<a href="https://docs.zuse.sh/how-to/resume-with-another-provider">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/handoff-dark.webp" />
    <img src="./.github/readme/handoff-light.webp" width="100%" alt="Claude Code reaches its usage limit in Zuse, and the task continues in Codex with the plan and transcript attached" />
  </picture>
</a>

When one agent reaches its usage limit, or you want a second opinion, continue the same task in another agent on the same checkout. [Resume with another provider](https://docs.zuse.sh/how-to/resume-with-another-provider)

### Review before it ships

<a href="https://docs.zuse.sh/workspace/changes-pull-requests">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/review-dark.webp" />
    <img src="./.github/readme/review-light.webp" width="100%" alt="The Zuse changes view with a branch diff, files selected for the commit, and a pull request with passing checks" />
  </picture>
</a>

Each chat has its own **Diff** view. Comment on a line to send feedback to the agent, choose which files go into the commit, push, and open the pull request from the same place. [Changes and pull requests](https://docs.zuse.sh/workspace/changes-pull-requests)

### Local, cloud or your phone

<a href="https://www.zuse.sh/product/cloud">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./.github/readme/cloud-dark.webp" />
    <img src="./.github/readme/cloud-light.webp" width="100%" alt="A Codex chat running in Zuse Cloud on an Ubuntu computer, next to a phone notification from Slack" />
  </picture>
</a>

Move a chat to a fresh cloud computer when it should keep running after you close your laptop. Pair your phone with a computer over Wi-Fi, Tailscale or your account to follow chats, answer approvals and review changes. [Cloud](https://docs.zuse.sh/how-to/cloud-start-chat) · [Remote access](https://docs.zuse.sh/remote)

### And more

- **Built-in terminal and browser** for each chat, with page annotations you can send to the agent.
- **Project actions** for setup, dev servers and tests, shared through a committed `zuse.json`.
- **Plan mode, permissions and approvals** that work the same across agents.
- **`zuse serve`** to run the workspace on a server and use it from a browser.
- **Automations** that start agents on a schedule, a webhook, a Slack message, a GitHub event, or a Linear or Jira issue.

## Supported agents

Claude Code, Codex, Cursor, Devin, Grok, Hermes, Kiro, Muse Code, OpenCode, Pi, Oh My Pi and Antigravity are built in, alongside Zuse's own agent. Any [ACP](https://agentclientprotocol.com) agent, such as Gemini CLI, GitHub Copilot or goose, works too. Each runs from your own installation and login. [Providers](https://docs.zuse.sh/providers)

## Pricing

The desktop app is free during the beta. Zuse never charges for model tokens: agents use your own Claude, ChatGPT, Grok or other plans. Optional [Zuse Cloud](https://www.zuse.sh/pricing) computers cost $1 for the first week, then $20/month, or $50/month for Cloud Max.

## Documentation

- [Get started](https://docs.zuse.sh/start)
- [AI Interns and shared team memory](https://docs.zuse.sh/composer/interns)
- [Projects and worktrees](https://docs.zuse.sh/projects)
- [Providers](https://docs.zuse.sh/providers)
- [Remote access and mobile](https://docs.zuse.sh/remote)
- [Serve from a server](https://docs.zuse.sh/serve)

## Contributing

Bug reports and pull requests are welcome. [DEVELOPMENT.md](DEVELOPMENT.md) covers the repository layout, building from source and the architecture notes.

## License

[AGPL-3.0-only](LICENSE). Adapted third-party source keeps its attribution and license in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
