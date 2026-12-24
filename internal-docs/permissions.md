# Chat permissions

A new chat starts with the saved permission default. Choosing Ask for approval, Approve for me, or Full access in the composer also saves that choice as the global default for future chats across projects and app restarts. An existing chat retains its own configuration when the default changes. The temporary plan-mode toggle does not change the saved default.

Read only is a retired access level, not a composer selection. Stored `read-only` values load as Ask for approval; current plan mode is carried separately by `RunRequest.plan`. References to Read only below describe the historical adapter contract.

The canonical run contract is `RunRequest.sandbox` plus `autoApprove`. Approval bypass requires **both** `danger-full-access` and `autoApprove: true`, expressed by `RunRequest::auto_approves_tools()`. A stale auto-approval flag cannot authorize bypass for a restricted run. The native composer and browser persist existing-chat changes through `setChatConfig`, so later queued turns use the saved posture. Unconfirmed saves fence new sends until the current mode has been read again.

| Selection | Codex adapter | Claude adapter | Zuse harness |
| --- | --- | --- | --- |
| Ask for approval | Workspace-write sandbox, network restricted, on-request approvals | Default CLI permission mode; permission callbacks ask through Zuse's input bridge | Approval-required tool policy; commands run in the command sandbox |
| Approve for me | Workspace-write sandbox with the native `auto_review` reviewer | Native CLI `auto` permission mode | Not advertised; choose Ask instead |
| Full access | Danger-full-access sandbox and no wire approvals when explicitly opted in | Bypass permission mode when explicitly opted in | Full-access tool policy when explicitly opted in; sensitive-path checks still apply; no sandbox |
| Read only (legacy) | Read-only sandbox; escalation approval requests declined | Plan permission mode; permission callbacks for tools are denied | Plan tool policy |

## Command sandbox

Commands that the Zuse agent runs (`exec_command`, plus the processes behind `grep` and `glob`) are sandboxed by the operating system. The chat's access level stays the only choice a chat makes:

| Access level | Command sandbox |
| --- | --- |
| Read only (legacy) and plan mode | Commands stay denied; searches read and cannot write or use the network |
| Ask for approval | Write to the worktree, temp folders and tool caches; read anywhere the user can; no network |
| Full access | None |

The sandbox adds to approvals and replaces none: Ask for approval still asks before a command. Its job is to hold an approved command to what the user could reasonably have expected of it.

**Writable places.** The worktree, `$TMPDIR` and `/tmp`, Cargo's registry and git caches, and the npm and Bun caches when they exist. In a linked git worktree, also that worktree's own git folder and the repository's shared `objects`, `refs`, `logs` and `lfs`; shared hooks and config stay closed, because they run code in other checkouts. Roots are resolved when the chat's session opens, so a symlink swapped in later widens nothing.

**Network.** Off below Full access, the same rule the Codex adapter already sends. Loopback TCP works, so a command can talk to a server it started. DNS, UDP and connections elsewhere are refused. A service on this computer that listens on a socket file is reachable only if it is sandboxed too, so a container engine or a terminal server cannot act for the command; allowing the network adds name lookup and the SSH agent, nothing else local.

**Zuse's own ports** stay closed even after the network is allowed, because Zuse's API can switch the sandbox off. There is no list to maintain: the harness reads every TCP port its own process listens on just before each command, and on Linux checks again at each connection, so a port opened later is closed too. That covers loopback and the computer's own addresses.

**Zuse's own git.** A command can write its checkout's hooks and git config, and git runs programs named there. The harness records every folder a sandboxed command could write (`command-sandbox-folders.json` in the data directory; if it cannot be read, every folder counts). In those folders the engine runs git through `checkout_git`: subcommands that only read or locally change the checkout run inside a sandbox with the same writable places and no connections, and the rest run with `core.fsmonitor` off. New engine code that runs git in a checkout must go through `checkout_git::command`.

**When something is blocked.** The command ends as it would have, then the harness works out what was refused, asks through the ordinary permission prompt, and runs the command again from the start if the user agrees. The agent also gets the first run's output, because whatever that run did before it was blocked happens twice. The permission is the narrowest that helps: the network, one folder or file, or that exact command without the sandbox. The prompt names that grant, not the command: for the chat or the project, a network or folder grant covers every command. A path directly in the home folder or `/` is never offered as a folder. Allow for this chat and Always allow save an ordinary rule under the tool `zuse:sandbox`, read again for every command, so revoking it in Saved permission rules applies to the next one. A command that was blocked and declined tells the agent so. One that is blocked after its tool call returned sends the reason with its completion notice, and running it again asks. A command whose sandbox cannot start does not run.

A refused write is recognized from the command's own error output, then checked: the path must be outside the writable places and writable by this user without the sandbox. A command that swallows its error is reported as failed without a cause, and one that exits 0 is not questioned. On Linux the harness sees each refused connection. On macOS it does not, so it offers the network only for errors the sandbox itself produces, never for a plain refused connection.

**Where there is none.** Linux needs Landlock (Linux 5.13 or later, and enabled in the kernel); macOS uses Seatbelt; Windows has none. The engine tries a real sandboxed process once instead of reading a version number. Where that fails, the access menu says "No sandbox on this computer.", Settings → Default models says why, and commands run after the usual approvals, as before.

- **Interns.** Their policy approves escalations by itself, so a sandbox would only run commands twice. The access menu says "Interns run without a sandbox."
- **Cloud computers.** The whole computer is already isolated from the user's own, so commands there are not sandboxed again.

**Existing chats** use the sandbox too. The level name in the menu has to mean the same thing in every chat, the change only tightens, and whatever it blocks can be allowed from the prompt.

**The setting** is per computer (`command-sandbox.json`, `GetCommandSandbox` / `SetCommandSandbox`). It is not in the control API agents can call.

**How it is tested.** `crates/harness/tests/sandbox.rs` runs real commands under real enforcement and passes without checking anything where the computer has no sandbox. `scripts/ci-rust.sh` requires enforcement when the runner's kernel has Landlock and prints a notice when it does not.

The macOS sandbox has never been run: it was written against the same rules and checked only by reading. Before a release, run this on a Mac, from the repository root. It fails if the sandbox cannot start or lets anything through:

```sh
ZUSE_REQUIRE_SANDBOX=1 cargo test -p zuse-harness --test sandbox
```

**Limits.** Code that a command leaves behind can still run outside the sandbox in these places:

- Git actions that need the network or the repository's hooks (commit, push, pull, fetch, switching branches, creating worktrees, `gh`) run the hooks, filters, `core.sshCommand` and credential helpers the checkout names.
- The user's own shell and editor, and other agents, read files in the checkout, including their own hook settings.
- Tool caches are shared, so later unsandboxed builds read what a command wrote there.

Others:

- With the network allowed, a command can send out anything the user can read.
- Landlock does not cover `chmod`, `chown`, timestamps or extended attributes outside the writable places, or signals to other processes. Its first version (Linux 5.13 to 5.18) refuses renames across folders. Messages sent to a datagram socket file without connecting are not checked.
- On macOS, commands can still reach system services that open other programs and socket files in the shared temp folder, and a port Zuse opens after a command started is not closed to it.
- Confined git is offline, so it cannot fetch missing objects in a partial clone.
- Commands that receive a private value through `request_secret` run outside the sandbox, behind their own approval.
- In a linked worktree git prints that it cannot lock `packed-refs` after a commit; the commit is made. Deleting a branch there does need that file, so it asks for the shared git folder.
- Go, Gradle and pnpm caches are not in the writable list; they ask the first time.

**Other agents.** Codex gets its own sandbox from the same levels. Zuse passes Claude no sandbox setting and changes none the user made, and the access menu says nothing about a sandbox for agents where Zuse sets none.

## Adapters

Claude's ordinary permission rules still apply before its callback. Its plan mode and permission callback are provider controls, rather than a uniform OS sandbox supplied by Zuse. The CLI sends write requests through the callback in plan mode; Zuse denies those requests. The adapter targets CLI 2.1.228, which is newer than the documented shell-write callback change in 2.1.212. See [Claude's permission evaluation and plan-mode documentation](https://code.claude.com/docs/en/agent-sdk/permissions).

Content questions remain interactive even in Full access. Tool approval questions accept only an explicit Yes for their own question ID; No, missing answers, and a dropped resolver decline the action. Read-only escalation requests do not ask the user to bypass that mode. Changes to the sandbox require a new native provider runtime, rather than silently reusing a process launched with different permissions.

ACP adapters select advertised permission modes through config options or the first-class session mode API. Restricted runs do not default to a bypass mode; Read only requires an advertised planning/read-only mode. An agent that rejects the selected mode cannot start the prompt. Permission callbacks are scoped to the current session: foreign and missing owners are cancelled, content questions remain interactive, and only explicit Full access automatically chooses an allow option. That automatic choice prefers one-time permission over a persistent rule and never falls back to an unknown option kind. See the [ACP session mode contract](https://agentclientprotocol.com/protocol/v1/session-modes).

The HTTP/SSE adapter applies permission rules to each provider session, including resumed sessions, without editing server-wide configuration. Both supported wire generations receive their own schema: v1 uses `permission/pattern/action`, v2 uses `action/resource/effect`. Non-read-only sessions ask for tool execution while allowing file inspection and content questions; Full access answers owned permission requests once. Read only, including the built-in planning agent, denies unknown/write actions and permission escalations. The provider's default protected environment-file patterns remain denied. Mode, sandbox and agent changes cannot silently reuse a runtime with older settings.

A resumed session whose saved rules do not match must successfully apply an update before another prompt starts. Some older 2.x servers expose session creation rules without a session-update route; they can continue sessions already carrying the requested rules, but changing an older session's policy requires a server version with that route. Failure is reported instead of running under unconfirmed permissions.

The native Pi adapter installs a per-process access extension through its public `tool_call` and `user_bash` hooks. File inspection (`read`, `grep`, `find`, `ls`) remains available. Ask for approval confirms every other tool, including managed delegation/plugin tools, through the existing input bridge. Only an explicit Yes to the matching question authorizes execution; rejection, cancellation and a dropped input resolver deny it. Full access bypasses tool approval only through the shared run predicate. Read only denies every non-inspection tool and direct shell command, including when `autoApprove` is stale. These are provider tool controls, rather than uniform OS isolation.

Restricted Pi runs disable ambient extension discovery because those extensions can replace inspection tools or execute arbitrary startup code outside the approval hooks. The explicitly installed Zuse access/MCP bridges still load; global extension settings remain unchanged. Full access retains the user's installed extension discovery. A per-process readiness nonce must appear in Pi's extension command catalog before Zuse admits a prompt, and that internal command is omitted from the product's available-command list. A failed guard load stops the run. Actual Pi 0.85.1, using a local mock model and the real file-writing tool, verifies approval, rejection, dropped answers, explicit bypass, stale flags and read-only denial without API usage. This does not establish the permission behavior of arbitrary trusted extensions in Full access.

Automatic approval judging uses the native Codex and Claude reviewers already wired by `SandboxLevel::Auto`; unsupported harnesses disable that choice, and provider escalations still ask. The remaining native SDK adapter permission audit, and physical desktop/live installed-provider acceptance remain open gates. Subprocess fixture coverage verifies wire policies, callback routing and decisions; it does not prove OS isolation of installed tools or every provider integration.

Saved approval rules live on the execution host, in `journals/permission-rules.sqlite` inside the active engine profile. A typed `ToolApproval` marks provider approval callbacks; content questions and private-secret questions carry no authority to create a rule. Eligible prompts offer **Always allow in this chat** and **Always allow in project**. A grant matches the provider-qualified tool, canonical checkout directory and exact resource key. Known file-write/edit schemas for Claude, Pi and Zuse bind to their file-write capability and target path across later write/edit operations and content changes; content, replacement text and file-version preconditions do not become permission keys. Known command schemas omit display descriptions, reasons and timeout hints while retaining the command, working directory and other execution options. Unknown schemas retain complete structured inputs. JSON object key order is canonicalized; shell prefixes, wildcards and truncated display previews never match. Project IDs share a rule collection across project chats, with a canonical-directory fallback for project-less chats; exact checkout matching keeps relative actions in different worktrees separate.

Evaluation runs in the engine input bridge: read-only denial → native automatic-review escalation / forced prompt → chat override → project rule → ask. Read only declines callbacks even with a saved allow and a stale `autoApprove` flag. Sensitive paths, credential/login operations, plan exit and declared privilege escalations stay interactive and cannot create persistent grants. Existing provider sandboxes and plan-mode gates remain in force. Native review escalations cannot be silently approved by a saved grant. Missing ownership, replaced runs, malformed/multiple answers, unavailable rule storage and audit failures fail closed.

The composer's **Agent access → Saved permission rules…** modal follows the reference inspector: compact icon/resource rows, decision badges, relative timestamps, a row edit menu, and inline revoke confirmation. Chat overrides and recent activity are collapsible. It lists the current project's defaults plus this chat's overrides. It can change an exact rule to Allow, Ask or Deny, move its scope, remove it, and refresh recent activity. Scope moves that conflict with an existing rule fail without overwriting either rule. `ListPermissionRules`, `UpdatePermissionRule` and `RemovePermissionRule` derive project ownership from `chatId` on the target execution device; callers cannot supply an arbitrary project key or modify another chat's private rule. Rule mutations commit atomically with their audit entries. Request decisions include an input digest, sandbox, source and matched rule ID; the inspector returns the latest 100 activity entries while the full local audit remains in SQLite. Rules affect callbacks the provider sends to Zuse: Full access and native reviewers can execute actions without emitting an approval request, so the local ledger is not a complete provider execution log.

ACP saved grants use an unambiguous one-time allow option and the complete tool-call context, including its kind and `rawInput` (excluding the transport-only `toolCallId`); unknown/incomplete callback schemas remain interactive. The HTTP adapter stores exact resource/metadata requests and always sends a one-time wire reply. Pi's installed access guard marks its own confirmations with its per-process readiness nonce; ordinary extension dialogs do not acquire approval authority. Native Zuse, Codex and Claude callbacks retain full inputs independently of display previews. Codex callbacks without an explicit command or complete file-path list stay interactive and cannot create persistent grants. The engine keeps matching metadata in the parked request and strips it from the published question; transcripts keep display copy/options rather than a second raw tool payload. The optional `approvalPrompt` field carries only a sanitized action/resource, native answer labels, and the engine's persistent-choice availability. The native approval surface uses the reference permission card's action buttons and code-style resource preview, without a free-text answer editor. This display field has no grant authority; the engine overwrites provider-supplied presentation and evaluates against its private parked metadata.

Reference behavior: [permission contract](https://github.com/swarajbachu/zuse/blob/main/packages/contracts/src/permission.ts), [permission service](https://github.com/swarajbachu/zuse/blob/main/apps/server/src/provider/layers/permission-service.ts), [inspector](https://github.com/swarajbachu/zuse/blob/main/apps/renderer/src/components/permissions-inspector.tsx), [native automatic review, #705](https://github.com/swarajbachu/zuse/pull/705), and [shared permission broker routing, #752](https://github.com/swarajbachu/zuse/pull/752).


Native Linux component captures use an isolated temporary engine profile and scripted approval data: [approval prompt](images/approval-rules/approval-prompt-dark.png), [dark inspector](images/approval-rules/permission-inspector-dark.png), and [light inspector](images/approval-rules/permission-inspector-light.png). The capture setup submits the project grant through the production composer answer path and loads the inspector over real local RPC. Its policy assertions verify the chat denial override and read-only ceiling. These images do not establish live-provider or physical-platform acceptance.

The native capture fixture is reproducible with `cargo build -p zuse-ui --example approval-rules-fixture --features appshots-fixture,browser-fixture`. Run `target/debug/examples/approval-rules-fixture <output-directory>` under Xvfb with a Vulkan driver and Python Pillow. It uses the production Shell, Composer, and Inspector, exercises the normal answer RPC, and renders default/edit/revoke states in a temporary project. The UI follows the reference [permission card](https://github.com/swarajbachu/zuse/blob/main/apps/renderer/src/components/permission-card.tsx) and [inspector](https://github.com/swarajbachu/zuse/blob/main/apps/renderer/src/components/permissions-inspector.tsx).
