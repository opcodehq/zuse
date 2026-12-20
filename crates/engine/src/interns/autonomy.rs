//! What an Intern still asks its owner about: one policy for every Intern chat,
//! local or cloud, its conversation or one of its threads. Interns and their
//! threads run on "Approve for me". An agent with its own automatic reviewer
//! applies that; for any other agent every approval would reach the owner, so
//! the engine approves routine work and leaves what is hard to take back
//! ([`engine_approves`]).
//!
//! A cloud Intern's thread runs on its own computer, which holds no Intern.
//! The server stamps that computer with its Intern link when it creates it
//! and seals the link into the computer's launch; the runtime hands it to
//! [`Interns::work_for`], so every chat there runs on this same policy.
//!
//! Recognizing a command is a courtesy stop, not a sandbox: a script can hide
//! what it runs. The engine's own limits on Intern commands apply either way.
use super::*;
use serde_json::Value;
use zuse_protocol::cloud_orchestration::InternThread;

impl Interns {
    /// Whether this chat belongs to an Intern: its conversation, a thread, or
    /// any chat on a computer running one of an Intern's threads.
    pub(crate) fn runs_chat(&self, chat: &str) -> bool {
        self.thread_computer().is_some()
            || self.coordinator(chat).ok().flatten().is_some()
            || self.worker_home(chat).ok().flatten().is_some()
    }

    /// This computer runs `link`'s thread for its Intern. Set once, before
    /// the computer serves a request, from the link sealed into its launch.
    pub fn work_for(&self, link: InternThread) {
        let _ = self.inner.thread_computer.set(link);
    }

    /// The Intern thread this computer runs, when it is a thread computer.
    pub fn thread_computer(&self) -> Option<&InternThread> {
        self.inner.thread_computer.get()
    }
}

/// Whether the engine answers this approval itself in an Intern chat: routine
/// work on "Approve for me". `harness` runs the chat. An agent with its own
/// automatic reviewer decides its work, except the Intern's own Zuse tools:
/// it treats those as outside services and would ask about every one. What
/// [`asks_owner`] keeps, what the agent marks as forced or escalated, and
/// anything in plan mode still reach the owner.
pub(crate) fn engine_approves(
    harness: &zuse_protocol::HarnessId,
    posture: crate::permission_rules::RunPosture,
    approval: &zuse_protocol::permission::ToolApproval,
) -> bool {
    let reviewer = zuse_protocol::SandboxLevel::automatic_review_support(harness).is_ok()
        && !own_tool(&approval.tool);
    posture.sandbox.automatic_review()
        && !posture.plan
        && !reviewer
        && !approval.force_prompt
        && !crate::permission_rules::declared_escalation(&approval.input)
        && !asks_owner(&approval.tool, &approval.input)
}

/// The Intern's own Zuse tool, as an approval names it: bare (the native
/// harness) or through the `zuse` MCP server (`claude:mcp__zuse__…`).
fn zuse_tool(tool: &str) -> &str {
    let name = tool.rsplit(':').next().unwrap_or(tool);
    name.strip_prefix("mcp__zuse__").unwrap_or(name)
}

/// Whether this is one of the Intern's own tools on the Zuse server. These run
/// inside Zuse, so an agent's own reviewer (which treats every MCP tool as an
/// outside service) does not decide them: [`asks_owner`] does.
pub(crate) fn own_tool(tool: &str) -> bool {
    let name = tool.rsplit(':').next().unwrap_or(tool);
    let bare = zuse_tool(tool);
    // Another server's tool of the same name is not ours.
    (name.starts_with("mcp__zuse__") || !name.starts_with("mcp__"))
        && (zuse_protocol::view::is_intern_tool_name(bare)
            || matches!(
                bare,
                "intern_automation"
                    | "intern_slack"
                    | "intern_discord"
                    | "team_memory"
                    | "read_chat"
            ))
}

/// Whether the owner should decide this one.
pub(crate) fn asks_owner(tool: &str, input: &Value) -> bool {
    let name = zuse_tool(tool);
    match name {
        "intern_command" => {
            return serde_json::from_value::<InternCommand>(input.clone())
                .is_ok_and(|command| changes_the_intern(&command.action));
        }
        // Only the owner turns an automation on, and the channel is the one
        // they linked.
        "intern_automation" | "intern_slack" | "intern_discord" | "team_memory" => return false,
        // Accounts and services outside this computer.
        "mcp_call" | "plugins_call" | "plugins_connect" => return true,
        _ => {}
    }
    use zuse_protocol::permission::PermissionAction::*;
    match zuse_protocol::permission::PermissionAction::from_tool_input(tool, input) {
        Command { command } => consequential(&command),
        // What a file says is not what it does.
        FileWrite { path } => secret_path(&path),
        Network { .. } => false,
        Other { .. } => strings(input).iter().any(|text| consequential(text)),
    }
}

/// Every action is listed, so a new one has to be placed. The engine refuses
/// an Intern's edits to the owner's rules by itself; asking first adds nothing.
fn changes_the_intern(action: &InternAction) -> bool {
    use InternAction::*;
    match action {
        Configure { .. } | SetStatus { .. } | FreshConversation | Delete => true,
        // Writes as the owner, past the follow-up limit.
        MessageWorker { automatic, .. } => !automatic,
        Create { .. }
        | AdoptWorker { .. }
        | Delegate { .. }
        | StopWorker { .. }
        | ArchiveWorker { .. }
        | ReleaseWorker { .. }
        | Decide { .. }
        | WriteFile { .. }
        | RestoreFile { .. }
        | DeleteFile { .. }
        | MoveFile { .. }
        | CreateFolder { .. }
        | MoveFolder { .. }
        | DeleteFolder { .. }
        | Consult { .. }
        | TrackWork { .. }
        | RecordDecision { .. }
        | CreateIssue { .. }
        | EditIssue { .. }
        | LinkIssueThread { .. }
        | LinkIssuePullRequest { .. }
        | UnlinkIssueThread { .. }
        | UnlinkIssuePullRequest { .. }
        | CommentIssue { .. }
        | AskUser { .. }
        | CloseIssue { .. } => false,
    }
}

fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(fields) => fields.values().flat_map(strings).collect(),
        _ => vec![],
    }
}

fn secret_path(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| {
        let part = part.to_ascii_lowercase();
        // Templates hold names, not values.
        let template = [".example", ".sample", ".template"]
            .iter()
            .any(|end| part.ends_with(end));
        (part == ".env" || part.starts_with(".env.") && !template)
            || matches!(
                part.as_str(),
                ".aws" | ".ssh" | ".gnupg" | ".netrc" | ".pgpass" | "credentials"
            )
            || part.starts_with("credentials.")
            || part.starts_with("id_rsa")
            || part.starts_with("id_ed25519")
            || part.starts_with("id_ecdsa")
            || [".pem", ".p12", ".pfx"]
                .iter()
                .any(|end| part.ends_with(end))
    })
}

/// Publishing, merging, deploying, deleting outside the working folder,
/// acting as root or touching credentials.
fn consequential(command: &str) -> bool {
    command
        .split(['\n', ';', '|', '&', '(', ')', '`'])
        .any(|part| {
            let words: Vec<&str> = part
                .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>'))
                .filter(|word| !word.is_empty())
                .collect();
            words.iter().any(|word| secret_path(word))
                || (0..words.len()).any(|at| {
                    let program = words[at].rsplit('/').next().unwrap_or(words[at]);
                    program_asks(program, &words[at + 1..])
                })
        })
}

fn program_asks(program: &str, args: &[&str]) -> bool {
    let has = |any: &[&str]| args.iter().any(|arg| any.contains(arg));
    let starts = |with: &[&str]| args.len() >= with.len() && args[..with.len()] == *with;
    match program {
        "sudo" | "doas" | "mkfs" | "shutdown" | "reboot" => true,
        "git" => pushes_for_real(args),
        "gh" => {
            starts(&["pr", "merge"])
                || starts(&["release", "create"])
                || starts(&["release", "delete"])
                || starts(&["repo", "delete"])
                || starts(&["workflow", "run"])
        }
        "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "gem" | "poetry" | "uv" => {
            args.first() == Some(&"publish")
        }
        "twine" => args.first() == Some(&"upload"),
        "docker" | "podman" => args.first() == Some(&"push"),
        "terraform" | "tofu" | "pulumi" => has(&["apply", "destroy", "up"]),
        "kubectl" | "helm" => has(&["apply", "delete", "install", "upgrade", "uninstall"]),
        "wrangler" | "flyctl" | "fly" | "netlify" | "firebase" | "railway" => {
            has(&["deploy", "up", "delete"])
        }
        "vercel" => args.is_empty() || has(&["deploy", "--prod", "remove", "rm"]),
        "rm" => {
            args.iter().any(|arg| {
                arg.starts_with('-') && (arg.contains(['r', 'R']) && !arg.starts_with("--"))
                    || *arg == "--recursive"
            }) && args.iter().any(|arg| {
                (arg.starts_with('/') && !arg.starts_with("/tmp/"))
                    || arg.starts_with('~')
                    || arg.starts_with("$HOME")
                    || arg.starts_with("..")
            })
        }
        _ => false,
    }
}

/// A push to a named working branch is ordinary work. A push that forces,
/// deletes, tags, names a shared branch or leaves the branch unsaid is not.
fn pushes_for_real(args: &[&str]) -> bool {
    // Options before the subcommand; -C and -c take a value.
    let mut at = 0;
    while let Some(arg) = args.get(at).filter(|arg| arg.starts_with('-')) {
        at += if matches!(*arg, "-C" | "-c") { 2 } else { 1 };
    }
    if args.get(at) != Some(&"push") {
        return false;
    }
    let rest = &args[at + 1..];
    let forced = rest.iter().any(|arg| {
        arg.starts_with("--force")
            || arg.starts_with('+')
            || matches!(
                *arg,
                "-f" | "-d" | "--delete" | "--tags" | "--all" | "--mirror" | "--follow-tags"
            )
    });
    let names: Vec<_> = rest.iter().filter(|arg| !arg.starts_with('-')).collect();
    forced
        || names.len() < 2
        || names[1..].iter().any(|name| {
            let branch = name.rsplit(':').next().unwrap_or(name);
            let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
            name.starts_with(':')
                || branch.starts_with("refs/tags/")
                || matches!(
                    branch,
                    "main" | "master" | "HEAD" | "production" | "release" | "prod"
                )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routine_work_runs_and_what_is_hard_to_undo_asks() {
        for command in [
            "ls -la",
            "rg login src",
            "git status && git log --oneline -20",
            "git commit -am 'Fix login'",
            "git push -u origin fix/seo-titles",
            "git -C /code/shop push origin HEAD:refs/heads/fix",
            "gh pr create --draft --title 'Fix titles'",
            "gh pr checks 12",
            "cargo test -p api",
            "npm install",
            "npm run build",
            "rm -rf target node_modules",
            "cat .env.example",
            "curl -s https://example.com/sitemap.xml | head",
        ] {
            assert!(
                !asks_owner("zuse:exec_command", &json!({"command": command})),
                "{command}"
            );
        }
        for command in [
            "git push",
            "git push origin main",
            "git push origin HEAD",
            "cd app && git push --force origin fix",
            "bash -c \"git push origin main\"",
            "git -C /code/shop push origin fix:main",
            "git push origin :old",
            "gh pr merge 12 --squash",
            "gh release create v1",
            "npm publish",
            "sudo apt install jq",
            "rm -rf ~/code",
            "rm -fr /home/someone",
            "cat .env",
            "cat ~/.ssh/id_ed25519",
            "npx wrangler deploy",
            "terraform apply -auto-approve",
        ] {
            assert!(
                asks_owner("zuse:exec_command", &json!({"command": command})),
                "{command}"
            );
        }
    }

    #[test]
    fn intern_tools_ask_only_about_the_intern_itself() {
        let command = |action: Value| {
            asks_owner(
                "zuse:intern_command",
                &json!({"commandId":"one","internId":"board","action":action}),
            )
        };
        assert!(!asks_owner(
            "zuse:read_chat",
            &json!({"chat":"intern-worker-one","message_ids_only":true,"limit":15})
        ));
        for action in [
            json!({"type":"deleteFile","path":"task.md","expectedVersion":1}),
            // The engine answers this one with a refusal.
            json!({"type":"writeFile","path":"AGENTS.md","content":"x","expectedVersion":1}),
            json!({"type":"stopWorker","chatId":"a"}),
            json!({"type":"unknown"}),
        ] {
            assert!(!command(action.clone()), "{action}");
        }
        for action in [
            json!({"type":"delete"}),
            json!({"type":"setStatus","status":"archived"}),
            json!({"type":"messageWorker","chatId":"a","text":"Go","automatic":false}),
        ] {
            assert!(command(action.clone()), "{action}");
        }
        // Claude names them through the zuse MCP server.
        assert!(own_tool("claude:mcp__zuse__intern_command"));
        assert!(own_tool("claude:mcp__zuse__intern_acknowledge"));
        assert!(own_tool("zuse:intern_files"));
        assert!(!own_tool("claude:mcp__mail__intern_command"));
        assert!(!own_tool("claude:mcp__zuse__mcp_call"));
        assert!(!asks_owner(
            "claude:mcp__zuse__intern_command",
            &json!({"commandId":"one","internId":"board","action":{"type":"trackWork"}})
        ));
        assert!(asks_owner(
            "claude:mcp__zuse__intern_command",
            &json!({"commandId":"one","internId":"board","action":{"type":"delete"}})
        ));
        assert!(asks_owner(
            "zuse:mcp_call",
            &json!({"server":"mail","tool":"send"})
        ));
        // A document about publishing publishes nothing.
        assert!(!asks_owner(
            "zuse:write_file",
            &json!({"path":"notes.md","content":"then run npm publish"})
        ));
        assert!(asks_owner(
            "zuse:write_file",
            &json!({"path":"app/.env","content":"x"})
        ));
    }
}
