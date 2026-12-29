//! Which processes belong to what: agents, the commands and MCP servers they
//! started, terminals and dev servers. Works on a list alone, so it can be
//! tested with a made-up one.
use super::processes::{Process, below};
use std::collections::{HashMap, HashSet};
use zuse_protocol::HarnessId;
use zuse_protocol::running::{ChatName, Item, Kind};

/// A process Zuse started and knows: an agent or a terminal's shell.
pub(super) struct Known {
    pub pid: u32,
    pub kind: Kind,
    /// How to stop it: see [`super::Target`].
    pub id: String,
    pub agent: Option<HarnessId>,
    pub name: String,
    pub chat: Option<ChatName>,
}

/// A dev server, by the process that listens.
pub(super) struct Server {
    pub name: String,
    pub port: u16,
}

/// Programs that run something else, which says more than their own name.
const RUNNERS: &[&str] = &[
    "node", "bun", "deno", "python", "python3", "ruby", "perl", "java", "uv", "uvx",
];
/// Programs whose first word says what they do.
const WITH_COMMANDS: &[&str] = &[
    "brew", "bun", "bunx", "cargo", "deno", "docker", "dotnet", "gh", "git", "go", "gradle",
    "kubectl", "make", "mvn", "npm", "npx", "pip", "pnpm", "pnpx", "swift", "uv", "uvx", "yarn",
    "zuse",
];
const SHELLS: &[&str] = &[
    "bash",
    "cmd",
    "dash",
    "fish",
    "ksh",
    "powershell",
    "pwsh",
    "sh",
    "zsh",
];
/// Script names that say nothing; the folder they are in does.
const PLAIN_SCRIPTS: &[&str] = &["__main__", "bin", "cli", "index", "main", "run", "server"];
const PLAIN_FOLDERS: &[&str] = &["bin", "build", "dist", "lib", "out", "src"];

/// The file name in `path` without its folder and extension.
fn stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, "exe" | "js" | "cjs" | "mjs" | "ts" | "py" | "sh" | "rb" | "cmd" | "jar")) => {
            stem
        }
        _ => name,
    }
}

fn program(process: &Process) -> &str {
    // A login shell's name starts with a dash.
    let name = process.args.first().unwrap_or(&process.name);
    stem(name).trim_start_matches('-')
}

/// Short, and made of what names are made of: no spaces, `=` or quotes, which
/// code and secrets on a command line have.
fn is_word(arg: &str) -> bool {
    (1..=48).contains(&arg.len())
        && arg.starts_with(|first: char| first.is_ascii_alphanumeric() || first == '@')
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '-' | '_' | '.' | ':'))
}

/// The script a runner runs, unless it runs code given on the command line.
fn script(args: &[String]) -> Option<&str> {
    let mut args = args.iter().skip(1);
    let first =
        args.find(|arg| !arg.starts_with('-') || matches!(arg.as_str(), "-c" | "-e" | "-m"));
    match first?.as_str() {
        "-c" | "-e" => None,
        "-m" => args.next().map(String::as_str).filter(|name| is_word(name)),
        path if path.contains(char::is_whitespace) => None,
        path => {
            let mut parts = path.rsplit(['/', '\\']).map(stem);
            let name = parts.next().filter(|name| !name.is_empty())?;
            if !PLAIN_SCRIPTS.contains(&name) {
                return Some(name);
            }
            parts
                .find(|folder| !folder.is_empty() && !PLAIN_FOLDERS.contains(folder))
                .or(Some(name))
        }
    }
}

/// What a process is, from its program and at most one more word. A command
/// line can hold secrets and file names; none of its other parts is shown.
fn label(process: &Process) -> String {
    let program = program(process);
    if WITH_COMMANDS.contains(&program)
        && let Some(command) = process
            .args
            .iter()
            .skip(1)
            .find(|arg| !arg.starts_with('-'))
        && is_word(command)
        && !command.contains('/')
    {
        return format!("{program} {command}");
    }
    if RUNNERS.contains(&program)
        && let Some(script) = script(&process.args)
    {
        return script.to_owned();
    }
    program.to_owned()
}

/// The name of an MCP server, when the command line is one's.
fn mcp_name(process: &Process) -> Option<String> {
    let mentions = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("mcp"))
    };
    let arg = process
        .args
        .iter()
        .find(|arg| !arg.starts_with('-') && !arg.contains(char::is_whitespace) && mentions(arg));
    let Some(arg) = arg else {
        return mentions(&process.name).then(|| stem(&process.name).to_owned());
    };
    if let Some((_, address)) = arg.split_once("://") {
        return address
            .split(['/', '?', '@', ':'])
            .find(|part| mentions(part))
            .map(str::to_owned);
    }
    if arg.starts_with('@') {
        let version = arg[1..].find('@').map_or(arg.len(), |at| at + 1);
        return Some(arg[..version].to_owned());
    }
    let part = arg
        .rsplit(['/', '\\'])
        .map(stem)
        .find(|part| mentions(part))?;
    let part = part.split('@').next().unwrap_or(part);
    Some(match part.eq_ignore_ascii_case("mcp") {
        true => format!("{} mcp", program(process)),
        false => part.to_owned(),
    })
}

/// How [`super::Running::stop`] finds a process again.
fn process_id(process: &Process) -> String {
    format!("process:{}:{}", process.pid, process.started)
}

fn item(id: String, kind: Kind, name: String, own: &[&Process]) -> Item {
    Item {
        id,
        parent: None,
        kind,
        agent: None,
        name,
        chat: None,
        port: None,
        cpu: own.iter().map(|process| process.cpu).sum(),
        memory_bytes: own.iter().map(|process| process.memory).sum(),
    }
}

/// Sort `all` (the process `root` and everything below it) into items.
/// Whether each terminal runs something is in the second part.
pub(super) fn sorted(
    root: u32,
    all: &[Process],
    known: &[Known],
    servers: &HashMap<u32, Server>,
) -> (Vec<Item>, HashSet<String>) {
    let ids = |process: &Process| (process.pid, process.parent);
    let mut items = Vec::new();
    let mut busy = HashSet::new();
    let mut taken = HashSet::new();
    let known_pids: HashSet<u32> = known.iter().map(|known| known.pid).collect();
    // One that ended since the list was made has no processes any more.
    let mut trees: Vec<_> = known
        .iter()
        .map(|known| (known, below(known.pid, all, ids)))
        .filter(|(_, tree)| !tree.is_empty())
        .collect();
    // The oldest first, so rows stay where they are.
    trees.sort_by_key(|(known, tree)| {
        let terminal = known.kind == Kind::Terminal;
        (terminal, tree[0].started, known.pid)
    });
    for (known, tree) in trees {
        let process = tree[0];
        let mut own = vec![process];
        let mut started = Vec::new();
        let mut next = vec![known.pid];
        while let Some(parent) = next.pop() {
            let mut children: Vec<_> = tree
                .iter()
                .filter(|child| child.parent == parent && child.pid != known.pid)
                .filter(|child| !known_pids.contains(&child.pid))
                .collect();
            children.sort_by_key(|child| (child.started, child.pid));
            for child in children {
                // An agent's launcher and the agent are one agent.
                if known.kind == Kind::Agent && label(child) == label(process) {
                    own.push(child);
                    next.push(child.pid);
                    continue;
                }
                let branch = below(child.pid, all, ids);
                let server = branch.iter().find_map(|process| servers.get(&process.pid));
                let mcp = (known.kind == Kind::Agent && !SHELLS.contains(&program(child)))
                    .then(|| branch.iter().find_map(|process| mcp_name(process)))
                    .flatten();
                let (kind, name) = match (mcp, server) {
                    (Some(name), _) => (Kind::McpServer, name),
                    (None, Some(server)) => (Kind::DevServer, server.name.clone()),
                    (None, None) if known.kind == Kind::Agent => {
                        // The shell around a command says nothing.
                        let named = branch
                            .iter()
                            .find(|process| !SHELLS.contains(&program(process)))
                            .unwrap_or(child);
                        (Kind::Tool, label(named))
                    }
                    (None, None) => {
                        busy.insert(known.id.clone());
                        own.extend(branch);
                        continue;
                    }
                };
                if known.kind == Kind::Terminal {
                    busy.insert(known.id.clone());
                }
                taken.extend(branch.iter().map(|process| process.pid));
                started.push(Item {
                    parent: Some(known.id.clone()),
                    chat: known.chat.clone(),
                    port: server.filter(|_| kind == Kind::DevServer).map(|s| s.port),
                    ..item(process_id(child), kind, name, &branch)
                });
            }
        }
        taken.extend(own.iter().map(|process| process.pid));
        items.push(Item {
            agent: known.agent.map(Into::into),
            chat: known.chat.clone(),
            ..item(known.id.clone(), known.kind, known.name.clone(), &own)
        });
        items.append(&mut started);
    }
    let rest: Vec<_> = below(root, all, ids)
        .into_iter()
        .filter(|process| !taken.contains(&process.pid))
        .collect();
    items.insert(0, item("zuse".into(), Kind::Zuse, "Zuse".into(), &rest));
    (items, busy)
}
