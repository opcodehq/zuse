//! What an approval asks for, across every agent's own wording, and whether a
//! saved category ([`PermissionGrant`]) covers it.
use super::{approval_payload, operands, shell};
use serde_json::Value;
use std::path::{Path, PathBuf};
use url::Url;
use zuse_harness::native_tools::permission::sensitive;
use zuse_protocol::permission::{
    FileAccess, FileScope, GrantChoice, PermissionGrant, RuleEffect, ToolApproval,
};

/// More families than this in one command read better as "All commands".
const MAX_PROGRAMS: usize = 4;

enum Subject {
    Command(String),
    Files {
        access: FileAccess,
        paths: Vec<PathBuf>,
        /// Where the chat works.
        project: PathBuf,
    },
    Site(String),
    Tool(String),
}

/// What a lasting answer to `approval` can cover, the suggested one first.
pub(super) fn choices(approval: &ToolApproval) -> Vec<(GrantChoice, Vec<PermissionGrant>)> {
    let mut choices: Vec<Vec<PermissionGrant>> = Vec::new();
    match subject(approval) {
        Some(Subject::Command(command)) => {
            if let Some(programs) =
                shell::programs(&command).filter(|programs| programs.len() <= MAX_PROGRAMS)
            {
                choices.push(
                    programs
                        .into_iter()
                        .map(|program| PermissionGrant::Command { program })
                        .collect(),
                );
            }
            choices.push(vec![PermissionGrant::AllCommands]);
        }
        Some(Subject::Files {
            access,
            paths,
            project,
        }) => {
            let scope = if paths.iter().all(|path| contains(&project, path, access)) {
                Some(FileScope::Project)
            } else {
                common_folder(&paths).map(FileScope::Folder)
            };
            for scope in scope.into_iter().chain([FileScope::Anywhere]) {
                choices.push(vec![PermissionGrant::Files { access, scope }]);
            }
        }
        Some(Subject::Site(host)) => choices.push(vec![PermissionGrant::Site { host }]),
        Some(Subject::Tool(tool)) => {
            let server = server(&tool).map(str::to_owned);
            choices.push(vec![PermissionGrant::Tool { tool }]);
            choices.extend(server.map(|server| vec![PermissionGrant::Server { server }]));
        }
        None => {}
    }
    choices
        .into_iter()
        .map(|grants| (GrantChoice::of(&grants), grants))
        .collect()
}

/// A saved category, as [`decide`] weighs it.
pub(super) struct GrantRule {
    pub id: String,
    pub grant: PermissionGrant,
    pub effect: RuleEffect,
    /// A rule of this chat goes before one of the project.
    pub in_chat: bool,
}

/// The rule that settles `approval`; None when `rules` don't cover all of it.
pub(super) fn decide<'a>(approval: &ToolApproval, rules: &'a [GrantRule]) -> Option<&'a GrantRule> {
    if rules.is_empty() {
        return None;
    }
    let find = |covers: &dyn Fn(&PermissionGrant) -> bool| {
        let strictest = |in_chat: bool| {
            rules
                .iter()
                .filter(|rule| rule.in_chat == in_chat && covers(&rule.grant))
                .max_by_key(|rule| strictness(rule.effect))
        };
        strictest(true).or_else(|| strictest(false))
    };
    match subject(approval)? {
        Subject::Command(command) => {
            let every = find(&|grant| *grant == PermissionGrant::AllCommands);
            match shell::programs(&command) {
                Some(programs) => together(programs.into_iter().map(|program| {
                    find(&|grant| {
                        matches!(grant, PermissionGrant::Command { program: granted } if *granted == program)
                    })
                    .or(every)
                })),
                // A command the user stopped may hide in this one.
                None if rules.iter().any(|rule| {
                    matches!(rule.grant, PermissionGrant::Command { .. })
                        && rule.effect != RuleEffect::Allow
                }) =>
                {
                    None
                }
                None => every,
            }
        }
        Subject::Files {
            access,
            paths,
            project,
        } => together(paths.iter().map(|path| {
            find(&|grant| match grant {
                PermissionGrant::Files {
                    access: granted,
                    scope,
                } if *granted >= access => match scope {
                    FileScope::Anywhere => true,
                    FileScope::Project => contains(&project, path, access),
                    FileScope::Folder(folder) => contains(Path::new(folder), path, access),
                },
                _ => false,
            })
        })),
        Subject::Site(host) => find(
            &|grant| matches!(grant, PermissionGrant::Site { host: granted } if *granted == host),
        ),
        Subject::Tool(name) => find(&|grant| match grant {
            PermissionGrant::Tool { tool } => *tool == name,
            PermissionGrant::Server { server: granted } => server(&name) == Some(granted.as_str()),
            _ => false,
        }),
    }
}

/// One action with several parts goes ahead when a rule allows each of them;
/// a part that is denied or asks settles it for all.
fn together<'a>(parts: impl Iterator<Item = Option<&'a GrantRule>>) -> Option<&'a GrantRule> {
    let parts: Vec<_> = parts.collect();
    let settled = parts
        .iter()
        .flatten()
        .copied()
        .max_by_key(|rule| strictness(rule.effect))?;
    (settled.effect != RuleEffect::Allow || parts.iter().all(Option::is_some)).then_some(settled)
}

fn strictness(effect: RuleEffect) -> u8 {
    match effect {
        RuleEffect::Allow => 0,
        RuleEffect::Ask => 1,
        RuleEffect::Deny => 2,
    }
}

/// Git runs what is written into its own folder, so editing the files of a
/// project does not include that.
fn contains(folder: &Path, path: &Path, access: FileAccess) -> bool {
    path.strip_prefix(folder).is_ok_and(|inside| {
        access == FileAccess::Read
            || !inside
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case(".git"))
    })
}

fn subject(approval: &ToolApproval) -> Option<Subject> {
    let payload = approval_payload(&approval.input);
    let cwd = text(&approval.input, &["cwd"]).map(PathBuf::from);
    let files = |access: FileAccess, named: Vec<String>| {
        let project = resolve(cwd.as_deref()?, ".")?;
        let paths = named
            .iter()
            .map(|path| resolve(&project, path))
            .collect::<Option<Vec<_>>>()?;
        (!paths.is_empty()).then_some(Subject::Files {
            access,
            paths,
            project,
        })
    };
    let (agent, tool) = approval.tool.split_once(':')?;
    match agent {
        "acp" => return acp_subject(payload, &files),
        "http" => return http_subject(tool, payload, &files),
        "codex" if tool == "item/fileChange/requestApproval" => {
            return files(FileAccess::Edit, paths_in(payload.get("changes")?)?);
        }
        _ => {}
    }
    if let Some(command) = payload.get("command").and_then(command_text) {
        return Some(Subject::Command(command));
    }
    let path = || text(payload, &["file_path", "path", "notebook_path"]).map(str::to_owned);
    match tool.to_ascii_lowercase().as_str() {
        "read" | "read_file" | "read_image" | "notebookread" => {
            files(FileAccess::Read, vec![path()?])
        }
        // Without a path these search where the chat works.
        "glob" | "grep" | "ls" | "find" => {
            files(FileAccess::Read, vec![path().unwrap_or_else(|| ".".into())])
        }
        "write" | "edit" | "multiedit" | "notebookedit" | "write_file" | "edit_file"
        | "multi_edit" => files(FileAccess::Edit, vec![path()?]),
        "webfetch" | "web_fetch" => site(text(payload, &["url"])?),
        _ => Some(Subject::Tool(outside_tool(agent, tool, payload)?)),
    }
}

/// The tool a call is for. Zuse's `mcp_call` and `plugins_call` reach many, so
/// those are named by the one inside; None when it isn't said.
fn outside_tool(agent: &str, tool: &str, payload: &Value) -> Option<String> {
    let (server, name) = match tool.strip_prefix("mcp__zuse__").unwrap_or(tool) {
        "mcp_call" => (text(payload, &["server"])?, text(payload, &["tool"])?),
        "plugins_call" => text(payload, &["address"])?.rsplit_once('/')?,
        _ => return Some(format!("{agent}:{tool}")),
    };
    Some(format!("{agent}:mcp__{server}__{name}"))
}

/// ACP agents say what kind of action it is and which files it touches; the
/// title is free text and names no tool.
fn acp_subject(
    call: &Value,
    files: &dyn Fn(FileAccess, Vec<String>) -> Option<Subject>,
) -> Option<Subject> {
    let raw = call.get("rawInput").unwrap_or(&Value::Null);
    let named = || {
        call.get("locations")
            .and_then(paths_in)
            .filter(|paths| !paths.is_empty())
            .or_else(|| {
                text(
                    raw,
                    &[
                        "file_path",
                        "filePath",
                        "path",
                        "AbsolutePath",
                        "TargetFile",
                    ],
                )
                .map(|path| vec![path.to_owned()])
            })
    };
    match call.get("kind")?.as_str()? {
        "execute" => ["command", "cmd", "CommandLine"]
            .iter()
            .find_map(|key| raw.get(*key).and_then(command_text))
            .map(Subject::Command),
        "read" | "search" => files(FileAccess::Read, named()?),
        "edit" | "delete" | "move" => files(FileAccess::Edit, named()?),
        "fetch" => site(text(raw, &["url", "Url"])?),
        _ => None,
    }
}

fn http_subject(
    action: &str,
    request: &Value,
    files: &dyn Fn(FileAccess, Vec<String>) -> Option<Subject>,
) -> Option<Subject> {
    let resources: Vec<String> = request
        .get("resources")
        .or_else(|| request.get("patterns"))?
        .as_array()?
        .iter()
        .map(|resource| resource.as_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    let folders = || {
        resources
            .iter()
            .map(|path| path.trim_end_matches('*').to_owned())
            .collect()
    };
    match action {
        "bash" => request
            .get("metadata")
            .and_then(|metadata| text(metadata, &["command"]))
            .map(str::to_owned)
            .or_else(|| (!resources.is_empty()).then(|| resources.join("\n")))
            .map(Subject::Command),
        "read" | "glob" | "grep" | "list" | "external_directory" => {
            files(FileAccess::Read, folders())
        }
        "edit" | "write" => files(FileAccess::Edit, folders()),
        "webfetch" => site(resources.first()?),
        _ => None,
    }
}

fn site(url: &str) -> Option<Subject> {
    let host = Url::parse(url).ok()?.host_str()?.to_owned();
    Some(Subject::Site(host))
}

fn server(tool: &str) -> Option<&str> {
    let name = tool.rsplit(':').next()?.strip_prefix("mcp__")?;
    name.split_once("__").map(|(server, _)| server)
}

fn text<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| value.get(*key)?.as_str())
        .filter(|text| !text.is_empty())
}

/// A command as one shell line. Separate arguments are quoted, so a space or
/// `;` inside one stays an argument.
fn command_text(command: &Value) -> Option<String> {
    let text = match command {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| Some(format!("'{}'", part.as_str()?.replace('\'', r"'\''"))))
            .collect::<Option<Vec<_>>>()?
            .join(" "),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

fn paths_in(items: &Value) -> Option<Vec<String>> {
    items
        .as_array()?
        .iter()
        .map(|item| Some(item.get("path")?.as_str()?.to_owned()))
        .collect()
}

/// The real place of `path`, following links, also when it doesn't exist yet.
/// None when that can't be told, so no folder covers it.
fn resolve(cwd: &Path, path: &str) -> Option<PathBuf> {
    if path.starts_with('~') {
        return None;
    }
    let full = cwd.join(path);
    let mut existing = full.as_path();
    let mut missing = Vec::new();
    loop {
        if let Ok(real) = std::fs::canonicalize(existing) {
            return Some(
                missing
                    .iter()
                    .rev()
                    .fold(real, |path, part| path.join(part)),
            );
        }
        // Only what isn't there yet: a link to a missing file does exist, and
        // writing through it lands somewhere else.
        match std::fs::symlink_metadata(existing) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
        // `file_name` is None for `..`, whose target is unknown here.
        missing.push(existing.file_name()?.to_owned());
        existing = existing.parent()?;
    }
}

/// The folder that holds every path; None when that is the whole disk.
fn common_folder(paths: &[PathBuf]) -> Option<String> {
    let folder_of = |path: &PathBuf| {
        if path.is_dir() {
            path.clone()
        } else {
            path.parent().unwrap_or(path).to_owned()
        }
    };
    let mut folder = folder_of(paths.first()?);
    while !paths.iter().all(|path| path.starts_with(&folder)) {
        folder = folder.parent()?.to_owned();
    }
    folder.parent()?;
    Some(folder.to_str()?.to_owned())
}

/// Whether `approval` reaches keys, passwords or a login, which always ask.
/// Prose and code that only mention them don't.
pub(super) fn touches_credentials(approval: &ToolApproval) -> bool {
    let guarded = |tool: &str| {
        let tool = tool.to_ascii_lowercase();
        ["login", "private-secret", "exitplanmode", "exit_plan"]
            .iter()
            .any(|name| tool.contains(name))
    };
    // An ACP title is free text, such as the command itself.
    if !approval.tool.starts_with("acp:") && guarded(&approval.tool) {
        return true;
    }
    match subject(approval) {
        Some(Subject::Command(command)) => {
            return command_touches_credentials(&command, cfg!(windows));
        }
        // The tool behind `mcp_call` or `plugins_call`.
        Some(Subject::Tool(tool)) if guarded(&tool) => return true,
        _ => {}
    }
    let body = super::file_body_fields(approval).unwrap_or_default();
    match approval_payload(&approval.input) {
        // What is written into a file is no path.
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| !body.contains(&key.as_str()) && names_secret(value)),
        payload => names_secret(payload),
    }
}

fn names_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => text.len() <= 4096 && !text.contains('\n') && secret_path(text),
        Value::Array(items) => items.iter().any(names_secret),
        Value::Object(fields) => fields.values().any(names_secret),
        _ => false,
    }
}

fn secret_path(path: &str) -> bool {
    let path = Path::new(path.trim());
    sensitive(path)
        || path.components().any(|part| {
            [".gnupg", zuse_protocol::pasted_keys::STORE_FOLDER]
                .iter()
                .any(|folder| part.as_os_str().eq_ignore_ascii_case(folder))
        })
}

/// On `windows` nothing says which shell runs `command`. Git Bash takes `\` for
/// an escape, cmd and PowerShell for a folder, so a key in either reading counts.
pub(super) fn command_touches_credentials(command: &str, windows: bool) -> bool {
    let words: Vec<&str> = command
        .split(|c: char| c.is_whitespace() || "\"'`=:;|&()<>,".contains(c))
        .filter(|word| !word.is_empty())
        .collect();
    let signs_in = words.windows(2).any(|pair| {
        pair[1] == "login"
            && matches!(
                pair[0],
                "auth" | "aws" | "az" | "docker" | "gcloud" | "npm" | "vercel"
            )
    });
    // `C:\project\.env`, also inside a script.
    let on_a_drive = words.windows(2).any(|pair| {
        matches!(pair[0].as_bytes(), [drive] if drive.is_ascii_alphabetic())
            && pair[1].starts_with('\\')
            && secret_path(&pair[1].replace('\\', "/"))
    });
    // `cat credentials` opens a file, `rg credentials` doesn't.
    let opens_key = |command: &str| {
        operands::operands(command).iter().any(|word| {
            !word.contains('\n')
                && word
                    .split(['=', ':', ',', '@'])
                    .any(|part| !part.is_empty() && secret_path(part))
        })
    };
    signs_in
        || on_a_drive
        || words.into_iter().any(|word| {
            // `credentials` and `item.key` alone are words or code.
            let path = word.contains('/')
                || (!word.ends_with(".key")
                    && (word.starts_with('.')
                        || word.starts_with("id_")
                        || [".pem", ".p12", ".pfx"]
                            .iter()
                            .any(|end| word.ends_with(end))));
            path && secret_path(word)
        })
        || opens_key(command)
        || (windows && opens_key(&command.replace('\\', "/")))
}
