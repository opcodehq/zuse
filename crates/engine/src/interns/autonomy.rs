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

/// Whether the engine answers this approval itself in an Intern chat:
/// Interns run with near-full access across every harness (including Claude
/// Code and Codex when their own reviewer escalates a command), and only stop
/// to ask the owner on hard-no catastrophic actions ([`asks_owner`]) or plan
/// mode.
pub(crate) fn engine_approves(
    _harness: &zuse_protocol::HarnessId,
    posture: crate::permission_rules::RunPosture,
    approval: &zuse_protocol::permission::ToolApproval,
) -> bool {
    posture.sandbox.automatic_review()
        && !posture.plan
        && !approval.force_prompt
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

/// Whether the owner should decide this one. Only hard-no destructive calls
/// and Intern lifecycle changes ask; everything else runs freely.
pub(crate) fn asks_owner(tool: &str, input: &Value) -> bool {
    owner_question(tool, input).is_some()
}

/// What the owner is asked about this call, in plain words; None runs freely.
fn owner_question(tool: &str, input: &Value) -> Option<String> {
    let name = zuse_tool(tool);
    match name {
        "intern_command" => {
            return serde_json::from_value::<InternCommand>(input.clone())
                .ok()
                .and_then(|command| changes_the_intern(&command.action));
        }
        "intern_automation" | "intern_slack" | "intern_discord" | "team_memory" => return None,
        _ => {}
    }
    if sends_email(tool, input) {
        return Some(with_fields("Send an email?", input));
    }
    use zuse_protocol::permission::PermissionAction::*;
    match zuse_protocol::permission::PermissionAction::from_tool_input(tool, input) {
        Command { command } => hard_no_command(&command).map(|what| format!("{what}\n\n{command}")),
        FileWrite { .. } | Network { .. } => None,
        Other { .. } => strings(input)
            .into_iter()
            .find_map(|text| hard_no_command(text).map(|what| format!("{what}\n\n{text}"))),
    }
}

/// The text of a card that is still shown in an Intern chat, for the agents
/// whose own text is the raw call. None keeps the agent's text.
pub(crate) fn plain_question(approval: &zuse_protocol::permission::ToolApproval) -> Option<String> {
    use zuse_protocol::permission::PermissionAction::*;
    let (tool, input) = (&approval.tool, &approval.input);
    if let Some(question) = owner_question(tool, input) {
        return Some(question);
    }
    if !tool.starts_with("zuse:") && !tool.starts_with("claude:") {
        return None;
    }
    Some(
        match zuse_protocol::permission::PermissionAction::from_tool_input(tool, input) {
            Command { command } => format!("Run this command?\n\n{command}"),
            FileWrite { path } => format!("Change this file?\n\n{path}"),
            Network { url } => format!("Open this address?\n\n{url}"),
            Other { .. } => with_fields(
                &format!(
                    "Use {}?",
                    zuse_tool(tool).replace("__", " ").replace('_', " ")
                ),
                input,
            ),
        },
    )
}

/// `heading` and what the call was given, one plain line for each value.
fn with_fields(heading: &str, input: &Value) -> String {
    fn lines(name: &str, value: &Value, out: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    lines(name, value, out);
                }
            }
            Value::Array(items) if items.iter().any(|item| item.is_object() || item.is_array()) => {
                for item in items {
                    lines(name, item, out);
                }
            }
            Value::Array(items) => {
                let items: Vec<_> = items.iter().map(plain).collect();
                out.push(format!("{name}: {}", items.join(", ")));
            }
            Value::Null => {}
            value => out.push(format!("{name}: {}", plain(value))),
        }
    }
    fn plain(value: &Value) -> String {
        value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned)
    }
    let mut fields = Vec::new();
    lines("input", input, &mut fields);
    let text = format!("{heading}\n\n{}", fields.join("\n"));
    text.trim_end().chars().take(8000).collect()
}

/// What an Intern asks before it changes itself. Its threads are its own to
/// start, message, stop and resume, also when its owner just told it to. The
/// engine keeps every one of these to the Intern's own threads. Its name, look,
/// identity and purpose are its own too: every version of a file is kept, so
/// its owner can put one back. Every action is listed, so a new one has to be
/// placed. The engine refuses an Intern's edits to the owner's rules by
/// itself; asking first adds nothing.
fn changes_the_intern(action: &InternAction) -> Option<String> {
    use InternAction::*;
    match action {
        // Can't be undone.
        Delete => Some("Delete this Intern? This can't be undone.".into()),
        // Could replace the model, projects and limits its owner set.
        Configure { config } => Some(format!(
            "Change this Intern's settings?\n\nName: {}\nPurpose: {}\nModel: {}\nThreads at once: {}\nFollow-ups for each request: {}\nProjects: {}\nInterns it works with: {}",
            config.name,
            config.purpose,
            config
                .coordinator_model
                .model
                .as_deref()
                .unwrap_or(&config.coordinator_model.harness),
            config.max_concurrent_workers,
            config.max_followups,
            config.repositories.len(),
            config.collaborators.len(),
        )),
        // Could start an Intern its owner stopped.
        SetStatus { status } => Some(
            match status {
                InternStatus::Active => "Start this Intern again?",
                InternStatus::Paused => "Pause this Intern?",
                InternStatus::Stopped => "Stop this Intern and its threads?",
                InternStatus::Archived => "Archive this Intern and its threads?",
            }
            .into(),
        ),
        Create { .. }
        | SetIdentity { .. }
        | FreshConversation
        | MessageWorker { .. }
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
        | CloseIssue { .. }
        // The engine decides which of these the lead may do.
        | Lead { .. } => None,
    }
}

/// Whether this call sends an email out: an outside tool on a mail service
/// (or named for email) whose action sends, replies or forwards. It is reached
/// through the Zuse `mcp_call` (`server`, `tool`) or `plugins_call`
/// (`address` `service/action`), or called directly as an MCP tool
/// (`mcp__<server>__<tool>`). Reading, searching and drafting mail run freely
/// (owner rule: Interns ask only for emails out, pushes to main and
/// irreversible actions).
fn sends_email(tool: &str, input: &Value) -> bool {
    let name = tool.rsplit(':').next().unwrap_or(tool);
    let bare = zuse_tool(tool);
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or("");
    let (service, action) = match bare {
        "mcp_call" if !name.starts_with("mcp__") || name.starts_with("mcp__zuse__") => {
            (text("server").to_owned(), text("tool").to_owned())
        }
        "plugins_call" if !name.starts_with("mcp__") || name.starts_with("mcp__zuse__") => {
            let address = text("address");
            match address.rsplit_once('/') {
                Some((service, action)) => (service.to_owned(), action.to_owned()),
                None => (String::new(), address.to_owned()),
            }
        }
        _ => match name
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        {
            Some((server, tool)) if server != "zuse" => (server.to_owned(), tool.to_owned()),
            _ => return false,
        },
    };
    let words = |text: &str| -> Vec<String> {
        let mut spaced = String::new();
        let mut previous_lower = false;
        for c in text.chars() {
            if c.is_ascii_uppercase() && previous_lower {
                spaced.push(' ');
            }
            previous_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
            spaced.push(if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                ' '
            });
        }
        spaced.split_whitespace().map(str::to_owned).collect()
    };
    let mail = |word: &str| {
        matches!(
            word,
            "mail"
                | "email"
                | "emails"
                | "gmail"
                | "outlook"
                | "smtp"
                | "sendgrid"
                | "mailgun"
                | "postmark"
                | "mailchimp"
        ) || word.ends_with("mail")
    };
    let action_words = words(&action);
    let sends = action_words.iter().any(|word| {
        matches!(
            word.as_str(),
            "send" | "sends" | "reply" | "replyall" | "forward" | "deliver" | "sendmail"
        )
    });
    let on_mail =
        words(&service).iter().any(|word| mail(word)) || action_words.iter().any(|word| mail(word));
    sends && on_mail
}

fn strings(value: &Value) -> Vec<&str> {
    match value {
        Value::String(text) => vec![text],
        Value::Array(items) => items.iter().flat_map(strings).collect(),
        Value::Object(fields) => fields.values().flat_map(strings).collect(),
        _ => vec![],
    }
}

/// Hard-no destructive commands only: wiping home/root directories, formatting
/// disks, shutting down the machine, pushing to a shared branch or forcing a
/// push, deleting repositories, or dropping databases. Returns the question
/// for the owner.
fn hard_no_command(command: &str) -> Option<&'static str> {
    let lower = command.to_ascii_lowercase();
    if lower.contains("drop database") || lower.contains("drop schema") {
        return Some("Delete a database?");
    }
    command
        .split(['\n', ';', '|', '&', '(', ')', '`'])
        .find_map(|part| {
            let words: Vec<&str> = part
                .split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '<' | '>'))
                .filter(|word| !word.is_empty())
                .collect();
            (0..words.len()).find_map(|at| {
                let program = words[at].rsplit('/').next().unwrap_or(words[at]);
                program_asks(program, &words[at + 1..])
            })
        })
}

fn program_asks(program: &str, args: &[&str]) -> Option<&'static str> {
    let starts = |with: &[&str]| args.len() >= with.len() && args[..with.len()] == *with;
    match program {
        p if p == "mkfs" || p.starts_with("mkfs.") => Some("Erase a disk?"),
        "shutdown" | "reboot" | "poweroff" | "halt" => {
            Some("Turn this computer off or restart it?")
        }
        "dd" => args
            .windows(2)
            .any(|w| w[0] == "of" && w[1].starts_with("/dev/"))
            .then_some("Erase a disk?"),
        "git" => pushes_to_main_or_forces(args)
            .then_some("Push to a main branch, or overwrite or delete a branch?"),
        // Merging a pull request lands it on the shared branch: a push to
        // main by another road.
        "gh" if starts(&["repo", "delete"]) => Some("Delete a repository?"),
        "gh" if starts(&["pr", "merge"]) => Some("Merge a pull request?"),
        "rm" => (args.iter().any(|arg| {
            (arg.starts_with('-') && !arg.starts_with("--") && arg.contains(['r', 'R']))
                || *arg == "--recursive"
        }) && args.iter().any(|arg| {
            (arg.starts_with('/') && !arg.starts_with("/tmp/"))
                || arg.starts_with('~')
                || arg.starts_with("$HOME")
                || arg.starts_with("${HOME}")
                || arg.starts_with("..")
        }))
        .then_some("Delete files outside the project for good?"),
        _ => None,
    }
}

/// A push to a working branch runs freely. A push that lands on a shared
/// branch (main, master, production, prod) asks the owner, and so does any
/// push that forces or deletes, since it can't be undone (owner rule: Interns
/// run with full access and ask only for emails out, pushes to main and
/// irreversible actions).
fn pushes_to_main_or_forces(args: &[&str]) -> bool {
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
            || matches!(*arg, "-f" | "--delete" | "-d")
    });
    let names: Vec<_> = rest.iter().filter(|arg| !arg.starts_with('-')).collect();
    forced
        || names.iter().skip(1).any(|name| {
            let branch = name
                .trim_start_matches('+')
                .rsplit(':')
                .next()
                .unwrap_or(name);
            let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
            name.starts_with(':') || matches!(branch, "main" | "master" | "production" | "prod")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn routine_work_runs_and_only_hard_no_destructive_calls_ask() {
        for command in [
            "ls -la",
            "cd /home/user/repo && find infra internal-docs -maxdepth 3 2>/dev/null",
            "rg login src",
            "git status && git log --oneline -20",
            "git commit -am 'Fix login'",
            "git push",
            "git push -u origin fix/seo-titles",
            "git -C /code/shop push origin HEAD:refs/heads/fix",
            "gh pr create --draft --title 'Fix titles'",
            "gh pr checks 12",
            "cargo test -p api",
            "npm install",
            "npm run build",
            "rm -rf target node_modules",
            "rm -rf /tmp/scratch",
            "cat .env",
            "ssh ops@host uptime",
            "curl -s https://example.com/sitemap.xml | head",
        ] {
            assert!(
                !asks_owner("zuse:exec_command", &json!({"command": command})),
                "{command}"
            );
        }
        for command in [
            "git push origin main",
            "git push origin HEAD:main",
            "git push --force origin fix/seo-titles",
            "git push origin :old",
            "bash -c \"git push origin main\"",
            "git push --force origin main",
            "git push -f origin master",
            "git -C /code/shop push --force origin fix:main",
            "git push --force",
            "gh repo delete opcodehq/zuse",
            "gh pr merge 12 --squash",
            "cd app && gh pr merge --auto --merge",
            "rm -rf ~/code",
            "rm -fr /home/someone",
            "rm -rf /",
            "mkfs.ext4 /dev/sda1",
            "shutdown -h now",
            "dd if=/dev/zero of=/dev/sda",
            "psql -c 'DROP DATABASE production'",
        ] {
            assert!(
                asks_owner("zuse:exec_command", &json!({"command": command})),
                "{command}"
            );
        }

        // Engine approves routine commands on Claude Code & Codex too, not just Zuse.
        let approval = zuse_protocol::permission::ToolApproval::new(
            "claude:Bash",
            json!({"command": "cd /home/user/zuse && find infra -maxdepth 3 2>/dev/null"}),
            "Allow",
            "Deny",
        );
        let posture = crate::permission_rules::RunPosture::from(zuse_protocol::SandboxLevel::Auto);
        assert!(engine_approves(
            &zuse_protocol::HarnessId::ClaudeCode,
            posture,
            &approval
        ));
        assert!(engine_approves(
            &zuse_protocol::HarnessId::Codex,
            posture,
            &approval
        ));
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
            json!({"type":"unknown"}),
            // Who it is is its own; its settings are not.
            json!({"type":"writeFile","path":"SOUL.md","content":"x","expectedVersion":1}),
            json!({"type":"setIdentity","name":"Iris","mascot":"hex","color":"teal"}),
            // Its threads are its own, whoever asked for it.
            json!({"type":"delegate","worker":{"chatId":"a","deviceId":"d","spaceId":"s","objective":"Fix it","followups":0},"model":{"harness":"mock"},"base":"main"}),
            json!({"type":"messageWorker","chatId":"a","text":"Go on","automatic":false}),
            json!({"type":"messageWorker","chatId":"a","text":"Go on","automatic":true}),
            json!({"type":"stopWorker","chatId":"a"}),
            json!({"type":"archiveWorker","chatId":"a"}),
            json!({"type":"releaseWorker","chatId":"a"}),
            // Its earlier conversation is kept.
            json!({"type":"freshConversation"}),
        ] {
            assert!(!command(action.clone()), "{action}");
        }
        for action in [
            json!({"type":"delete"}),
            json!({"type":"setStatus","status":"archived"}),
            json!({"type":"setStatus","status":"active"}),
            json!({"type":"configure","config":crate::interns::tests::config()}),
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
        // Emails out ask, through every road an agent has to a mail tool.
        assert!(asks_owner(
            "zuse:mcp_call",
            &json!({"server":"mail","tool":"send"})
        ));
        // A document about publishing publishes nothing.
        assert!(!asks_owner(
            "zuse:write_file",
            &json!({"path":"notes.md","content":"then run npm publish"})
        ));
        assert!(!asks_owner(
            "zuse:write_file",
            &json!({"path":"app/.env","content":"x"})
        ));
    }

    /// Seen 2026-12-24 on staging: a card read `Allow intern_command?
    /// {"action":{"automatic":false,…`.
    #[test]
    fn a_card_says_what_the_intern_wants_in_plain_words() {
        let card = |tool: &str, input: Value| {
            plain_question(&zuse_protocol::permission::ToolApproval::new(
                tool, input, "Allow", "Deny",
            ))
        };
        let intern = |action: Value| json!({"commandId":"one","internId":"board","action":action});
        let mut configure = crate::interns::tests::config();
        configure.purpose = "Watch the releases".into();
        for (tool, input, says) in [
            (
                "zuse:intern_command",
                intern(json!({"type":"delete"})),
                vec!["Delete this Intern? This can't be undone."],
            ),
            (
                "claude:mcp__zuse__intern_command",
                intern(json!({"type":"configure","config":configure})),
                vec![
                    "Change this Intern's settings?",
                    "Purpose: Watch the releases",
                ],
            ),
            (
                "zuse:mcp_call",
                json!({"server":"gmail","tool":"send_message","arguments":
                    {"to":["a@b.test","c@d.test"],"subject":"Hello","draft":false}}),
                vec![
                    "Send an email?",
                    "to: a@b.test, c@d.test",
                    "subject: Hello",
                    "server: gmail",
                ],
            ),
            (
                "claude:Bash",
                json!({"command":"gh pr merge 12"}),
                vec!["Merge a pull request?", "gh pr merge 12"],
            ),
            (
                "zuse:read_file",
                json!({"path":"app/.env"}),
                vec!["Use read file?", "path: app/.env"],
            ),
        ] {
            let text = card(tool, input).unwrap();
            for part in says {
                assert!(text.contains(part), "{text}");
            }
            assert!(
                !text.contains('{') && !text.contains("intern_command"),
                "{text}"
            );
        }
        // Codex already says it in words of its own.
        assert_eq!(card("codex:item/fileChange", json!({"reason":"x"})), None);
    }

    /// Owner rule (ZUSE-298): emails out ask, whichever road the agent takes
    /// to a mail tool; reading, searching and drafting mail, and other
    /// services' sends (Slack, a webhook), run freely.
    #[test]
    fn an_email_out_asks_and_reading_mail_does_not() {
        for (tool, input) in [
            ("zuse:mcp_call", json!({"server":"mail","tool":"send"})),
            (
                "zuse:mcp_call",
                json!({"server":"gmail","tool":"send_message"}),
            ),
            (
                "zuse:mcp_call",
                json!({"server":"google","tool":"sendEmail"}),
            ),
            (
                "zuse:mcp_call",
                json!({"server":"outlook","tool":"reply_all"}),
            ),
            (
                "claude:mcp__zuse__mcp_call",
                json!({"server":"mail","tool":"forward"}),
            ),
            (
                "zuse:plugins_call",
                json!({"address":"mail/send","arguments":{"to":"a@b.test"}}),
            ),
            (
                "claude:mcp__zuse__plugins_call",
                json!({"address":"sendgrid/send","arguments":{}}),
            ),
            ("claude:mcp__gmail__send_email", json!({"to":"a@b.test"})),
            ("codex:mcp__resend__send_email", json!({"to":"a@b.test"})),
        ] {
            assert!(asks_owner(tool, &input), "{tool} {input}");
        }
        for (tool, input) in [
            (
                "zuse:mcp_call",
                json!({"server":"gmail","tool":"search_messages"}),
            ),
            (
                "zuse:mcp_call",
                json!({"server":"mail","tool":"create_draft"}),
            ),
            (
                "zuse:mcp_call",
                json!({"server":"slack","tool":"send_message"}),
            ),
            (
                "zuse:mcp_call",
                json!({"server":"linear","tool":"create_issue"}),
            ),
            (
                "zuse:plugins_call",
                json!({"address":"mail/list","arguments":{}}),
            ),
            ("claude:mcp__gmail__read_thread", json!({"id":"t1"})),
            ("claude:mcp__slack__send_message", json!({"text":"hi"})),
            (
                "claude:mcp__zuse__intern_slack",
                json!({"action":"post","text":"send an email"}),
            ),
        ] {
            assert!(!asks_owner(tool, &input), "{tool} {input}");
        }
    }
}
