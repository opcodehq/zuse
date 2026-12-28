//! Names programmers say that a speech model writes its own way. Only names
//! that mean nothing else are here, in any language: "rust" and "go" stay as
//! they were heard, and so do "vite" and "redis", which are everyday French.
//! Plain words such as "webhook" keep their capital at the start of a sentence.

/// How a name is written, then other ways a model writes what it hears. Case
/// is ignored, so a name that is only capitalized wrongly needs nothing more.
const NAMES: &[(&str, &[&str])] = &[
    ("CLI", &[]),
    ("Clippy", &[]),
    ("CSS", &[]),
    ("Docker", &[]),
    ("Dockerfile", &["docker file"]),
    ("ESLint", &["es lint"]),
    ("GitHub", &["git hub"]),
    ("GitLab", &["git lab"]),
    ("GraphQL", &["graph ql"]),
    ("gRPC", &["g rpc"]),
    ("HTML", &[]),
    ("HTTP", &[]),
    ("JavaScript", &["java script"]),
    ("JSON", &[]),
    ("JWT", &[]),
    (
        "kubectl",
        &[
            "kube control",
            "kube ctl",
            "cube control",
            "cube ctl",
            "cubectl",
            "cubectal",
        ],
    ),
    ("Kubernetes", &[]),
    ("LLM", &[]),
    ("MongoDB", &["mongo db"]),
    ("MySQL", &[]),
    ("nginx", &["engine x"]),
    ("Node.js", &["node js", "nodejs"]),
    ("npm", &[]),
    ("npx", &[]),
    ("OAuth", &["o auth"]),
    ("pnpm", &["p npm"]),
    ("PostgreSQL", &["postgre sql"]),
    ("Postgres", &["post gres"]),
    ("README", &[]),
    ("RPC", &[]),
    ("SDK", &[]),
    ("SQL", &[]),
    ("SQLite", &["sql lite", "sq lite"]),
    ("TypeScript", &["type script"]),
    ("URL", &[]),
    ("useEffect", &["useeffect"]),
    ("useState", &["usestate"]),
    ("Vitest", &[]),
    ("VS Code", &["vscode"]),
    ("WebSocket", &["web socket"]),
    ("YAML", &[]),
];

/// For models that take a list of words to expect.
pub(crate) fn terms() -> impl Iterator<Item = &'static str> {
    NAMES.iter().map(|(written, _)| *written)
}

/// Writes the names above the way programmers do and leaves the rest alone.
pub(crate) fn spell(text: &str) -> String {
    let mut spelled = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some((heard, written)) = starts_word(&spelled).then(|| name(rest)).flatten() {
            spelled.push_str(written);
            rest = &rest[heard..];
            continue;
        }
        let next = rest.chars().next().map_or(rest.len(), char::len_utf8);
        spelled.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    spelled
}

/// The longest name `text` starts with, as the bytes heard and its spelling.
fn name(text: &str) -> Option<(usize, &'static str)> {
    NAMES
        .iter()
        .flat_map(|(written, others)| {
            std::iter::once(written)
                .chain(*others)
                .map(move |heard| (*heard, *written))
        })
        .filter(|(heard, _)| {
            text.get(..heard.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(heard))
                && ends_word(&text[heard.len()..])
        })
        .max_by_key(|(heard, _)| heard.len())
        .map(|(heard, written)| (heard.len(), written))
}

/// A name inside a path, address or identifier is not a word of its own.
fn starts_word(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_none_or(|last| !last.is_ascii_alphanumeric() && !"./@_-\\".contains(last))
}

fn ends_word(after: &str) -> bool {
    let mut after = after.chars();
    match after.next() {
        None => true,
        Some('.') => after.next().is_none_or(char::is_whitespace),
        Some(next) => !next.is_ascii_alphanumeric() && !"/@_-\\".contains(next),
    }
}

#[cfg(test)]
mod tests {
    use super::spell;

    #[test]
    fn names_are_written_the_way_programmers_do() {
        assert_eq!(
            spell("Move the type script file to Github, then run NPM test."),
            "Move the TypeScript file to GitHub, then run npm test."
        );
        assert_eq!(
            spell("Engine X is down. Ask cubectal about the web socket on Node JS"),
            "nginx is down. Ask kubectl about the WebSocket on Node.js"
        );
        assert_eq!(
            spell("Die json-Datei auf Github"),
            "Die json-Datei auf GitHub"
        );
        assert_eq!(spell("このjsonをgithubに"), "このJSONをGitHubに");
    }

    #[test]
    fn everything_else_stays_as_heard() {
        for text in [
            "We use effect handlers and go on to the next one.",
            "Open github.com/zuse/json_tools and clip the rest.",
            "The reaction was swift. Élan, 確認, prefix, capital.",
            "Fais vite, je te redis tout. A strong tailwind.",
            "Check my SQL. Async code calls the webhook. Regex too.",
            "",
        ] {
            assert_eq!(spell(text), text);
        }
    }
}
