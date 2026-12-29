# Working on Zuse

Zuse runs coding agents on people's own computers and in the cloud, from
desktop, web and phone. The engine and desktop app are Rust. This page is how
we work; [DEVELOPMENT.md](DEVELOPMENT.md) has the setup and crate map, and
[GLOSSARY.md](GLOSSARY.md) has the words to use in code and copy.

If a rule here gets in the way of the task, say so and ask before breaking it.

## Write the version we want to keep

**Understand it first.** Read the code you are changing, its callers and the
doc for the area (table below). For a bug, find the cause and be able to say
why it happened before you edit anything.

**Build on what exists.** Search for the function, type, component or helper
that already does this, on every surface, before writing one. If it almost
fits, extend it and move its callers along. A second copy that is slightly
different is how most of our repeat bugs started.

**One owner per concept.** Which computer a call goes to, whether a chat is
busy, which model runs: each is decided in one place and everyone asks it.
Don't work it out again where you happen to need it.

**Fix it where it is wrong.** Correct the code that produces the bad state, not
each place that shows it. When a second bug has the same root as an earlier
one, stop patching: redesign that piece and delete the old path.

**Keep it small.** Solve today's problem with the fewest moving parts. No
options, layers or abstractions for needs nobody has yet. Existing complexity
isn't sacred: if the change can remove a branch or a mode, remove it.

**Leave one way of doing it.** When you replace something, delete what it
replaced in the same change, except where released apps, older runtimes or
stored data still need it. Don't grow the very large files: put new behaviour
in a focused module next to them.

### Shortcuts we don't take

- Special-casing the one input, chat or provider from the bug report.
- Hiding a failure: swallowed errors, a default that looks like success, a
  vague message in place of the real reason.
- Sleeps, retries or longer timeouts to cover a race or ordering bug.
- Weakening, skipping or deleting a test, or silencing a lint, to go green.
- Copying code because the shared version is awkward to reach.
- Stubs, fake data or a `TODO` in work reported as done.
- A flag that keeps old and new behaviour alive because choosing was hard.

If the right fix is much bigger than the request, don't quietly ship the small
one. Explain both, recommend one, and ask. If a stopgap really is needed, say
it is one and what the real fix would be.

Good foundations are not a licence to widen the task. Restructure what your
change needs; mention other problems you notice instead of fixing them.

## Foundations to build on

| For | Use | Read first |
| --- | --- | --- |
| Types and RPC methods shared by processes or clients | `crates/protocol`; describe each method in `methods/spec.rs` | [version-skew.md](internal-docs/version-skew.md) |
| Logic about what clients show | `crates/protocol/src/presentation` | |
| Desktop UI | `crates/ui`: `theme`, `card`, `popover`, `pickers`, `tooltip`, `motion` | [ui-parity.md](internal-docs/ui-parity.md) |
| Web UI | `apps/web-solid`: `src/ui` primitives and tokens, `src/core` for data | [ARCHITECTURE.md](apps/web-solid/ARCHITECTURE.md) |
| Phone connection code | `crates/mobile-bridge` over `crates/remote` | [remote.md](internal-docs/remote.md) |
| Sending a message | The one pipeline; no new send paths | [one-message-pipeline.md](internal-docs/foundation/one-message-pipeline.md) |
| Attachments, and which workspace a call acts in | `crates/ui/src/uploads.rs`, `Controller` | [one-workspace-binding-and-uploads.md](internal-docs/foundation/one-workspace-binding-and-uploads.md) |
| Agents (Claude Code, Codex and others) | `crates/providers` | [permissions.md](internal-docs/permissions.md) |
| Cloud computer providers | Adapters and manifests in `crates/cloud/src/providers` | [cloud-provider-port.md](internal-docs/cloud-provider-port.md) |
| Interns | `crates/engine/src/interns` | [interns.md](internal-docs/interns.md) |
| Text people read | `crates/i18n` | [localization.md](internal-docs/localization.md) |

Before changing cloud, Intern, Slack, runtime, update or start code, also read
the [reliability ledger](internal-docs/reliability/README.md) and its file for
that area. It lists what has already gone wrong and what must stay true.

## Cover every place it applies

A change that works only where you tested it is not finished. Check each of
these, and say which you left out and why:

- **Clients:** desktop, web (`apps/web-solid`), iOS and Android. Desktop is the
  reference for behaviour and look.
- **Where the chat runs:** this computer, another paired computer, the cloud;
  ordinary chats and Interns.
- **Every way in:** menus, shortcuts, command palette, Settings, CLI, agent
  tools.
- **Every agent:** supported, or clearly shown as not supported.
- **Every state:** loading, empty, failed, offline, and the way back out
  (archive and restore, connect and disconnect).
- **Older versions:** apps, servers and runtimes update separately. Only add
  optional fields, and use capabilities rather than version checks.
- **Speed:** no work or traffic that grows with history instead of with what
  changed, and no animation that repaints forever.

## Protect the machine you are on

You may be running inside the Zuse you are changing, beside other agents.

- Stop only processes you started, by the PID you saved. Never kill by name or
  path pattern.
- `~/.zuse-native` holds real chats. Never start a development engine on it,
  edit its databases or clean it up. The dev scripts use their own profiles.
- Run Rust through `python3 scripts/cargo_dev.py <check|test|run> -p <crate>`.
  It shares one build cache between worktrees; plain `cargo` can fill the disk.
- Other people's uncommitted work is not yours to stash, reset or delete.

## Prove it works

- Check the crates you touched, not the whole workspace; CI runs the rest.
  Finish with `cargo fmt --all --check`, plus
  `python3 scripts/check-localization.py` if you changed text. For web, run
  `bun run typecheck && bun run lint` in `apps/web-solid`.
- For a bug, reproduce it first, then show that the same steps now work.
- Add a test only if it meets the bar in [testing.md](internal-docs/testing.md).
  No new test is a fine answer; an unproven fix is not.
- **Verification means real usage, not scripts.** For anything people see or
  use, open the real app and go through it as they would. Passing tests, a
  green CI run and "deployed" don't prove that it works. Save screenshots in
  `.context/screens/`.
- For cloud, Intern, Slack, runtime or server changes, go through the everyday
  flows on staging. If one fails, nothing ships:
  1. Start a chat, send a message and get the reply.
  2. Create an Intern, local and cloud. It says hello and asks its question;
     answer it and get a reply.
  3. Mention Zuse in Slack, get the result in the thread, reply there without a
     mention, and open the same chat in the desktop app.
  4. Have an Intern start a worker thread. Its transcript shows while it runs
     and its result reaches the Intern.
  5. Message a sleeping computer and it wakes and answers. A server deploy
     under an open chat shows no reconnect notice.
- Report exactly what you checked and how. List everything else as **not
  verified**.

## Comments, docs and pull requests

- Comment only what the code can't show: a constraint, an outside quirk, the
  reason for a surprising choice.
- When a change makes a doc wrong, rewrite that part instead of adding another
  account below it. Scratch notes and evidence stay in `.context/`, out of
  commits.
- If people will notice the change, add a file to
  [`changelog.d/`](changelog.d/README.md). Never edit `CHANGELOG.md` for it.
- Always commit and push new changes to your own branch once your checks pass:
  fixes, merge conflicts, failing checks, review feedback. Never ask first,
  even if a repair prompt ends with "Ask before pushing". After a rebase, use
  `--force-with-lease`. Say what you pushed. Merging, releasing, `main` and
  other people's branches still need the user's say-so.
- Open a pull request only when asked. Its title says in plain words what
  changed for people, like "Fix spreadsheets that open empty".
