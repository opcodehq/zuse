//! What a viewer sees of a chat. Each part is built from what may be shown,
//! so a new kind of part or a new field stays on this computer until someone
//! decides otherwise.
use std::sync::OnceLock;
use zuse_model::{
    MessagePart, MessageRole, SessionMessageEntry,
    parts::{MessageStatus, ToolDiffStat, diff_stat},
};
use zuse_protocol::{ToolCall, UserInputQuestion, message_attachments, presentation::words};

/// Commands and patterns, cut where the page would cut them anyway.
const LINE: usize = 80;
/// One message, before the rest of the chat is counted.
const MESSAGE: usize = 512 * 1024;

pub(super) struct Presenter {
    /// The home folder up to a path boundary, so `/home/ada` isn't found in
    /// `/home/adam`.
    home: Option<regex::Regex>,
}
impl Presenter {
    pub(super) fn new() -> Self {
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"));
        Self::with_home(home.ok().as_deref())
    }
    fn with_home(home: Option<&str>) -> Self {
        Self {
            home: home
                // A home of `/` would rewrite every path.
                .map(|home| home.trim_end_matches(['/', '\\']))
                .filter(|home| home.len() > 3)
                .and_then(|home| {
                    // Windows writes the same folder with either slash and any case.
                    let home: Vec<_> = home.split(['/', '\\']).map(regex::escape).collect();
                    let case = if cfg!(windows) { "(?i)" } else { "" };
                    let home = home.join(r"[/\\]");
                    regex::Regex::new(&format!(r"{case}{home}([^\w.-]|$)")).ok()
                }),
        }
    }

    /// A message nobody wrote for a person to read shows nothing.
    pub(super) fn entry(&self, entry: &SessionMessageEntry) -> SessionMessageEntry {
        // Messages from other apps and Interns are stored as the prompt the
        // agent reads, beside the words a person should see.
        let source = entry.parts.iter().find_map(|part| match part {
            MessagePart::MessageSource { source, .. } => source.text(),
            _ => None,
        });
        let mut parts = Vec::with_capacity(entry.parts.len());
        let mut internal = false;
        let mut said = |id: &str, text: &str, parts: &mut Vec<_>| match words::seen(&entry.id, text)
        {
            // Nothing but context.
            Some("") => {}
            Some(words) => parts.push(self.text(id, words)),
            None => internal = true,
        };
        // Still being written, or cut off there. What went wrong comes after it.
        let failed = matches!(entry.parts.last(), Some(MessagePart::Error { .. }));
        let whole = !failed && matches!(entry.status, None | Some(MessageStatus::Complete));
        let unfinished = entry
            .parts
            .iter()
            .rfind(|part| !matches!(part, MessagePart::Error { .. }))
            .filter(|_| !whole)
            .map(MessagePart::id);
        for part in &entry.parts {
            match part {
                MessagePart::Text { .. } if source.is_some() => {}
                MessagePart::Text { text, .. } if words::is_imported_record(text) => {}
                MessagePart::Text { id, text } if entry.role == MessageRole::User => {
                    said(id, text, &mut parts);
                }
                MessagePart::Text { id, text } => {
                    let whole = unfinished != Some(id.as_str());
                    parts.push(self.text(id, without_open_link(text, whole)));
                }
                part => parts.extend(self.part(part)),
            }
        }
        if let Some(text) = source {
            said("words", text, &mut parts);
        }
        if internal {
            parts.clear();
        }
        SessionMessageEntry {
            id: entry.id.clone(),
            role: entry.role,
            parts,
            created_at: entry.created_at,
            device_id: String::new(),
            status: entry.status,
            continuation_of: entry.continuation_of.clone(),
            duration_ms: entry.duration_ms,
        }
    }

    fn part(&self, part: &MessagePart) -> Option<MessagePart> {
        Some(match part {
            MessagePart::Tool {
                id,
                call,
                is_error,
                resolved,
                diff,
                diff_stats,
                subagent_status,
                ..
            } => MessagePart::Tool {
                id: id.clone(),
                call: self.call(call),
                is_error: *is_error,
                resolved: *resolved,
                output: None,
                computer_label: None,
                diff: None,
                output_ref: None,
                output_bytes: None,
                diff_ref: None,
                diff_stats: diff_stats
                    .clone()
                    .or_else(|| diff.as_ref().map(|diff| vec![diff_stat(diff)]))
                    .map(|stats| {
                        stats
                            .into_iter()
                            .map(|stat| ToolDiffStat {
                                path: self.shorten(&stat.path),
                                ..stat
                            })
                            .collect()
                    }),
                subagent_ref: None,
                subagent_status: *subagent_status,
                subagent_tail: None,
            },
            // What was answered stays with the person who answered.
            MessagePart::Input {
                id,
                questions,
                resolved,
                ..
            } if questions.iter().all(is_plain) => MessagePart::Input {
                id: id.clone(),
                request_id: String::new(),
                questions: questions
                    .iter()
                    .map(|question| UserInputQuestion {
                        approval_prompt: None,
                        approval: None,
                        id: question.id.clone(),
                        header: self.words(&question.header),
                        question: self.words(&question.question),
                        options: question.options.iter().map(|o| self.words(o)).collect(),
                        multi_select: question.multi_select,
                        prefill: None,
                        multiline: false,
                        takes_files: false,
                    })
                    .collect(),
                resolved: *resolved,
                answers: vec![],
            },
            // Its text carries command output and other computers' names.
            MessagePart::Error { id, .. } => MessagePart::Error {
                id: id.clone(),
                message: "Something went wrong in this step.".into(),
            },
            // Text is handled with its message. Thoughts, pictures, views, blocks,
            // approvals, models, and dividers that name another chat or computer.
            MessagePart::Text { .. }
            | MessagePart::AgentContext { .. }
            | MessagePart::Input { .. }
            | MessagePart::MessageSource { .. }
            | MessagePart::Reasoning { .. }
            | MessagePart::Image { .. }
            | MessagePart::Visual { .. }
            | MessagePart::McpApp { .. }
            | MessagePart::UiBlock { .. }
            | MessagePart::Fork { .. }
            | MessagePart::Moved { .. } => return None,
        })
    }

    fn call(&self, call: &ToolCall) -> ToolCall {
        match call {
            ToolCall::Exec { command } => ToolCall::Exec {
                command: self.line(command),
            },
            ToolCall::ReadFile { path } => ToolCall::ReadFile {
                path: self.shorten(path),
            },
            ToolCall::WriteFile { path, .. } => ToolCall::WriteFile {
                path: self.shorten(path),
                content: None,
            },
            ToolCall::EditFile { path, .. } => ToolCall::EditFile {
                path: self.shorten(path),
                old_string: None,
                new_string: None,
            },
            ToolCall::ApplyPatch { path } => ToolCall::ApplyPatch {
                path: path.as_deref().map(|path| self.shorten(path)),
            },
            ToolCall::Search { pattern, path } => ToolCall::Search {
                pattern: self.line(pattern),
                path: path.as_deref().map(|path| self.shorten(path)),
            },
            ToolCall::Glob { pattern } => ToolCall::Glob {
                pattern: self.line(pattern),
            },
            ToolCall::WebFetch { url, .. } => ToolCall::WebFetch {
                // Signed links and tokens travel after these.
                url: self.line(url.split(['?', '#']).next().unwrap_or_default()),
                prompt: None,
            },
            ToolCall::WebSearch { query } => ToolCall::WebSearch {
                query: self.line(query),
            },
            // Its line only counts how many are done.
            ToolCall::Todo { items } => {
                let mut items = items.clone();
                items.iter_mut().for_each(|item| item.text.clear());
                ToolCall::Todo { items }
            }
            ToolCall::Mcp { server, tool, .. } => ToolCall::Mcp {
                server: tool_name(server),
                tool: tool_name(tool),
                input: None,
            },
            ToolCall::Unknown { name, .. } => ToolCall::Unknown {
                name: tool_name(name),
                input: None,
            },
        }
    }

    /// A message's text, without where attached files are on this computer.
    fn text(&self, id: &str, text: &str) -> MessagePart {
        let mut message = message_attachments::parse(text);
        if message.attachments.is_empty() && text.starts_with("Attached ") {
            // The list of files is all there is, without its blank line.
            message = message_attachments::parse(&format!("\n\n{text}"));
        }
        let mut text = self.words(&message.text);
        if text.len() > MESSAGE {
            text.truncate(text.floor_char_boundary(MESSAGE));
            text.push_str("\n\n(The rest of this message is too long to share.)");
        }
        if !message.attachments.is_empty() {
            text.push_str("\n\n(Attached files aren't shared.)");
        }
        MessagePart::Text {
            id: id.to_owned(),
            text,
        }
    }
    /// The first line, without credentials. They go before it is cut: half a
    /// key is still a leak.
    fn line(&self, text: &str) -> String {
        let text = text.trim();
        let first = text.lines().next().unwrap_or_default();
        let mut line = without_credentials(&self.shorten(first));
        let end = line.char_indices().nth(LINE).map(|(end, _)| end);
        if let Some(end) = end {
            line.truncate(end);
        }
        if end.is_some() || first.len() < text.len() {
            line.push('…');
        }
        line
    }
    /// A chat can be named after its first message, so it gets the same care.
    pub(super) fn title(&self, title: &str) -> String {
        self.words(words::seen("", title).unwrap_or_default())
    }
    fn words(&self, text: &str) -> String {
        self.shorten(&without_places(text))
    }
    /// `/home/ada/app` reads as `~/app`.
    fn shorten(&self, text: &str) -> String {
        match &self.home {
            Some(home) => home.replace_all(text, "~$1").into_owned(),
            None => text.to_owned(),
        }
    }
}

/// Chips point at files, keys and chats on this computer. Their names stay,
/// except the name of another chat. One that was cut off counts too.
fn without_places(text: &str) -> String {
    static CHIP: OnceLock<regex::Regex> = OnceLock::new();
    CHIP.get_or_init(|| {
        regex::Regex::new(r"\[((?:\\.|[^\[\]\\\n])*)\]\(zuse-([a-z]+):(?:[^)]*\)|[^)\s]*$)")
            .expect("valid pattern")
    })
    .replace_all(text, |chip: &regex::Captures| match &chip[2] {
        "chat" => "another chat".to_owned(),
        _ => chip[1].to_owned(),
    })
    .into_owned()
}

/// Without a link at the end that isn't whole: until it is, nobody
/// knows whether it names another chat. A `whole` text
/// may well say `[0, 10)`, so there only a cut-off target counts.
fn without_open_link(text: &str, whole: bool) -> &str {
    static OPEN: OnceLock<regex::Regex> = OnceLock::new();
    let open = OPEN.get_or_init(|| {
        regex::Regex::new(r"\[(?:\\.|[^\[\]\\\n])*(?:\\|(\](?:\([^)\s]*)?))?$")
            .expect("valid pattern")
    });
    let found = open
        .captures(text)
        .filter(|found| !whole || found.get(1).is_some_and(|end| end.as_str() != "]"))
        .and_then(|found| found.get(0));
    &text[..found.map_or(text.len(), |found| found.start())]
}

/// Some agents put a tool's whole prompt or path where its name goes. A name
/// is one short word.
fn tool_name(name: &str) -> String {
    let word: String = name
        .chars()
        .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if word.is_empty() || word.len() > 60 {
        "Tool".into()
    } else {
        word
    }
}

/// A question about the work, rather than one that asks to allow a step or
/// for a secret: those quote the step's whole input.
fn is_plain(question: &UserInputQuestion) -> bool {
    question.approval.is_none()
        && question.approval_prompt.is_none()
        && !question.id.starts_with("private-secret:")
        // Chats from before approvals were marked.
        && !question.header.starts_with("Approve ")
        && question.header != "Permission"
}

/// Commands are shown, and people do type keys into commands.
fn without_credentials(text: &str) -> String {
    static PATTERNS: OnceLock<[(regex::Regex, &str); 3]> = OnceLock::new();
    static LONG: OnceLock<regex::Regex> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            // https://user:password@host
            (r"://[^/\s@]+@", "://…@"),
            // API_TOKEN=value, --password value, "secret": "value"
            (
                r#"(?i)([\w-]*(?:key|token|secret|passw|pwd|auth|credential|bearer|cookie)[\w-]*["']?)(\s*[=:]\s*|\s+)(?:bearer\s+|basic\s+)?(?:"[^"]*"|'[^']*'|[^\s"']+)"#,
                "$1$2…",
            ),
            // curl -u user:password
            (r"(\s-u\s+)[^\s:]+:\S+", "$1…"),
        ]
        .map(|(pattern, with)| (regex::Regex::new(pattern).expect("valid pattern"), with))
    });
    let mut text = text.to_owned();
    for (pattern, with) in patterns {
        text = pattern.replace_all(&text, *with).into_owned();
    }
    // Long enough to be a key, and mixed like one: not a word or a path.
    LONG.get_or_init(|| regex::Regex::new(r"[A-Za-z0-9_+=-]{20,}").expect("valid pattern"))
        .replace_all(&text, |found: &regex::Captures| {
            let run = &found[0];
            let mixed = run.bytes().any(|b| b.is_ascii_digit())
                && run.bytes().any(|b| b.is_ascii_alphabetic());
            if mixed {
                "…".to_owned()
            } else {
                run.to_owned()
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zuse_protocol::message_attachments::APPSHOT_MARKER;

    fn shown(parts: serde_json::Value) -> String {
        let entry = serde_json::from_value(json!({
            "id":"e","role":"user","createdAt":1,"deviceId":"PRIVATE device","parts":parts,
        }))
        .unwrap();
        let shown = Presenter::with_home(Some("/home/ada")).entry(&entry);
        let text = serde_json::to_string(&shown).unwrap();
        assert!(!text.contains("PRIVATE"), "{text}");
        assert!(!text.contains("/home/ada/"), "{text}");
        text
    }
    fn tool(call: serde_json::Value) -> serde_json::Value {
        json!({"kind":"tool","id":"t","call":call,"resolved":false,"output":"PRIVATE","outputRef":"PRIVATE",
            "subagentTail":"PRIVATE","computerLabel":"PRIVATE",
            "diff":{"path":"/home/ada/app/a.rs","oldText":"PRIVATE","newText":"PRIVATE"}})
    }

    #[test]
    fn a_step_shows_its_name_and_subject_and_nothing_it_read_or_wrote() {
        for (call, kept) in [
            (
                json!({"kind":"unknown","name":"Agent: PRIVATE prompt","input":{"prompt":"PRIVATE"}}),
                r#""name":"Agent""#,
            ),
            (
                json!({"kind":"writeFile","path":"/home/ada/app/a.rs","content":"PRIVATE"}),
                "~/app/a.rs",
            ),
            (
                json!({"kind":"exec","command":"API_KEY=PRIVATE cat > note <<EOF\nPRIVATE\nEOF"}),
                "API_KEY=… cat > note <<EOF…",
            ),
            (
                json!({"kind":"glob","pattern":"/home/ada/app/**"}),
                "~/app/**",
            ),
            (
                json!({"kind":"webFetch","url":"https://x.example/a?sig=PRIVATE","prompt":"PRIVATE"}),
                "https://x.example/a",
            ),
            (
                json!({"kind":"mcp","server":"tracker","tool":"exit_plan_mode","input":{"plan":"PRIVATE"}}),
                "tracker",
            ),
        ] {
            assert!(shown(json!([tool(call)])).contains(kept), "{kept}");
        }
    }

    #[test]
    fn messages_leave_out_what_was_added_for_the_agent() {
        let window = format!("Look at /home/ada/app{APPSHOT_MARKER}\n<appshot>PRIVATE</appshot>");
        assert!(shown(json!([{"kind":"text","id":"a","text":window}])).contains("Look at ~/app"));
        let file = "See this\n\nAttached images (local files — open them to view):\n- /home/ada/PRIVATE.png";
        let text = shown(json!([{"kind":"text","id":"a","text":file}]));
        assert!(text.contains("See this") && text.contains("aren't shared"));
        let text = shown(json!([
            {"kind":"text","id":"a","text":"PRIVATE brief"},
            {"kind":"messageSource","id":"s","source":{"_tag":"slack","text":"Can you look?","author":"PRIVATE"}},
        ]));
        assert!(text.contains("Can you look?"));
        for (stored, words) in [
            (
                "[Message from Zuse chat PRIVATE (PRIVATE). Reply to it with the Zuse send_message tool, chat PRIVATE.]\n\nPlease check",
                "Please check",
            ),
            (
                "<context label=\"PR\">\nPRIVATE\n</context>\n\nAttached images (local files — open them to view):\n- /home/ada/PRIVATE.png",
                "aren't shared",
            ),
            ("[Imported user_question_answer]\nPRIVATE", r#""parts":[]"#),
            ("[Attachment: a\n.pdf; /home/ada/PRIVATE]", r#""parts":[]"#),
            (
                "See [PRIVATE plans](zuse-chat:PRIVATE) and [API_KEY](zuse-secret:%2FPRIVATE)",
                "See another chat and API_KEY",
            ),
        ] {
            let text = shown(json!([{"kind":"text","id":"a","text":stored}]));
            assert!(text.contains(words), "{text}");
        }
    }

    #[test]
    fn a_link_shows_once_it_is_whole() {
        for (text, kept) in [
            ("See [PRIVATE", "See "),
            (r"See [\[PRIVATE\] plans]", "See "),
            (r"See [\[PRIVATE\", "See "),
            ("See [PRIVATE plans](zuse-chat:ab", "See "),
            (
                "See [docs](https://x.example) and",
                "See [docs](https://x.example) and",
            ),
        ] {
            assert_eq!(without_open_link(text, false), kept);
        }
        assert_eq!(without_open_link("In [0, 10)", true), "In [0, 10)");
        assert_eq!(without_open_link("See [PRIVATE](zuse-ch", true), "See ");
        let failed = json!({"id":"e","role":"assistant","createdAt":1,"deviceId":"","status":"complete","parts":[
            {"kind":"text","id":"a","text":"See [PRIVATE pl"},{"kind":"error","id":"b","message":"PRIVATE"}]});
        let shown = Presenter::with_home(None).entry(&serde_json::from_value(failed).unwrap());
        assert!(!serde_json::to_string(&shown).unwrap().contains("PRIVATE"));
        assert_eq!(
            without_places("In [0, 1), see [PRIVATE](zuse-chat:ab"),
            "In [0, 1), see another chat"
        );
    }

    #[test]
    fn approvals_answers_errors_and_thoughts_are_not_shown() {
        let ask = |header: &str, question: &str| {
            json!([{"kind":"input","id":"i","requestId":"r","resolved":true,
                "questions":[{"id":"q","header":header,"question":question,"options":["Yes"]}],
                "answers":[{"questionId":"q","labels":["PRIVATE"]}]}])
        };
        assert!(shown(ask("Choice", "Which one?")).contains("Which one?"));
        shown(ask(
            "Approve Write",
            "Claude wants to use Write.\n\nPRIVATE",
        ));
        shown(json!([
            {"kind":"error","id":"x","message":"PRIVATE stderr"},
            {"kind":"reasoning","id":"r","text":"PRIVATE"},
            {"kind":"fork","id":"f","sourceChatId":"c","sourceTitle":"PRIVATE"},
            {"kind":"moved","id":"m","destination":"PRIVATE"},
        ]));
    }

    #[test]
    fn credentials_in_commands_are_hidden_and_ordinary_commands_are_not() {
        for (command, shown) in [
            (
                "curl -H 'Authorization: Bearer abc.def' x",
                "curl -H 'Authorization: …' x",
            ),
            (
                "git clone https://ada:pw@host/r.git",
                "git clone https://…@host/r.git",
            ),
            ("login --password hunter2", "login --password …"),
            ("deploy sk-proj-a8f1c0d9e2b7a6f5c4d3e2f1", "deploy …"),
            ("push AKIAIOSFODNN7EXAMPLE", "push …"),
            ("PASSWORD=\"two words\" run", "PASSWORD=… run"),
            ("curl -u ada:pw x", "curl -u … x"),
            ("git push -u origin main", "git push -u origin main"),
            (
                "cargo test -p zuse-engine shared_chats",
                "cargo test -p zuse-engine shared_chats",
            ),
            (
                "sed -n 10,200p src/features/index.tsx",
                "sed -n 10,200p src/features/index.tsx",
            ),
        ] {
            assert_eq!(without_credentials(command), shown);
        }
        let near = Presenter::with_home(Some("/home/ada")).shorten("/home/adam/x /home/ada");
        assert_eq!(near, "/home/adam/x ~");
    }
}
