//! What a shell command line does, as far as evidence cares: runs tests, runs
//! something else, or only looks.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Tests,
    Command,
    /// Reads files or state and proves nothing.
    Lookup,
}

/// A command line reduced to what identifies it when it runs again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shape {
    pub purpose: Purpose,
    /// The test command's program and subcommand, or the whole line.
    runner: Vec<String>,
    /// Its other arguments, without those that only change the output.
    filters: BTreeSet<String>,
    /// Folders the line changed into first.
    folders: Vec<String>,
}

impl Shape {
    /// Running `self` checks everything `earlier` did: the same command, or
    /// the same test runner in the same folder with fewer filters.
    pub fn covers(&self, earlier: &Self) -> bool {
        self.purpose == earlier.purpose
            && self.runner == earlier.runner
            && self.folders == earlier.folders
            && match self.purpose {
                Purpose::Tests => self.filters.is_subset(&earlier.filters),
                _ => self.filters == earlier.filters,
            }
    }
}

pub(super) fn shape(command: &str) -> Shape {
    let segments = flatten(command, 0);
    let mut folders = Vec::new();
    let mut purpose = Purpose::Lookup;
    let mut runner = Vec::new();
    let mut filters = BTreeSet::new();
    let mut words = Vec::new();
    for segment in &segments {
        if segment.words.first().is_some_and(|word| word == "cd") {
            folders.extend(segment.words.get(1).cloned());
            continue;
        }
        if let Some(split) = test_runner(&segment.words) {
            purpose = Purpose::Tests;
            runner.extend(segment.words[..split].iter().cloned());
            filters.extend(
                segment.words[split..]
                    .iter()
                    .filter(|word| !changes_only_output(word))
                    .cloned(),
            );
        } else if purpose == Purpose::Lookup && !is_lookup(segment) {
            purpose = Purpose::Command;
        }
        words.extend(segment.words.iter().cloned());
    }
    if purpose != Purpose::Tests {
        runner = words;
    }
    Shape {
        purpose,
        runner,
        filters,
        folders,
    }
}

#[derive(Debug, Default)]
struct Segment {
    words: Vec<String>,
    /// Output goes to a file, so even `cat` wrote something.
    writes: bool,
}

/// The simple commands of a line, with `bash -lc '…'`, `env`, `timeout` and
/// similar wrappers removed.
fn flatten(command: &str, depth: usize) -> Vec<Segment> {
    let mut out = Vec::new();
    for mut segment in split(command) {
        unwrap(&mut segment.words);
        let shell = segment
            .words
            .first()
            .is_some_and(|word| matches!(program(word), "bash" | "sh" | "zsh"));
        let script = segment
            .words
            .iter()
            .position(|word| {
                word.starts_with('-') && !word.starts_with("--") && word.ends_with('c')
            })
            .and_then(|at| segment.words.get(at + 1));
        if let (true, Some(script), true) = (shell, script, depth < 3) {
            out.extend(flatten(script, depth + 1));
        } else if !segment.words.is_empty() {
            out.push(segment);
        }
    }
    out
}

/// Drop leading assignments and wrappers that run the rest of the line.
fn unwrap(words: &mut Vec<String>) {
    loop {
        let Some(first) = words.first() else { return };
        let assignment = first.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        let wrapper = matches!(
            program(first),
            "sudo"
                | "env"
                | "time"
                | "nice"
                | "nohup"
                | "command"
                | "exec"
                | "xvfb-run"
                | "timeout"
        );
        if !assignment && !wrapper {
            return;
        }
        let timeout = program(first) == "timeout";
        words.remove(0);
        if wrapper {
            while words.first().is_some_and(|word| word.starts_with('-')) {
                words.remove(0);
            }
            // `timeout 60 cargo test`
            if timeout && !words.is_empty() {
                words.remove(0);
            }
        }
    }
}

fn program(word: &str) -> &str {
    word.rsplit(['/', '\\']).next().unwrap_or(word)
}

/// Split a line into simple commands at unquoted `;`, `&`, `|` and newlines.
/// This reads commands an agent already ran, so it only has to be right about
/// ordinary lines, never safe to execute from.
fn split(command: &str) -> Vec<Segment> {
    let command = without_heredocs(command);
    let mut segments = vec![Segment::default()];
    let mut word = String::new();
    let mut quoted = false;
    let mut chars = command.chars().peekable();
    fn end_word(segments: &mut [Segment], word: &mut String, quoted: &mut bool) {
        if !word.is_empty() || *quoted {
            let segment = segments.last_mut().expect("starts with one");
            segment.words.push(std::mem::take(word));
        }
        *quoted = false;
    }
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('\n') | None => {}
                Some(next) => word.push(next),
            },
            '\'' => {
                quoted = true;
                word.extend(chars.by_ref().take_while(|&c| c != '\''));
            }
            '"' => {
                quoted = true;
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' if chars.peek().is_some_and(|c| matches!(c, '"' | '\\' | '$')) => {
                            word.extend(chars.next());
                        }
                        c => word.push(c),
                    }
                }
            }
            '>' | '<' => {
                // `2>&1` and `2>/dev/null`: the digit belongs to the redirect.
                if word.chars().all(|c| c.is_ascii_digit()) {
                    word.clear();
                }
                end_word(&mut segments, &mut word, &mut quoted);
                while chars.peek().is_some_and(|c| matches!(c, '>' | '&' | ' ')) {
                    chars.next();
                }
                let mut target = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || matches!(c, ';' | '|' | '&') {
                        break;
                    }
                    target.push(c);
                    chars.next();
                }
                let descriptor = target.chars().all(|c| c.is_ascii_digit() || c == '-');
                if c == '>' && !descriptor && target != "/dev/null" {
                    segments.last_mut().expect("starts with one").writes = true;
                }
            }
            ';' | '|' | '&' | '\n' => {
                end_word(&mut segments, &mut word, &mut quoted);
                segments.push(Segment::default());
            }
            '#' if word.is_empty() && !quoted => {
                while chars.peek().is_some_and(|&c| c != '\n') {
                    chars.next();
                }
            }
            c if c.is_whitespace() => end_word(&mut segments, &mut word, &mut quoted),
            c => word.push(c),
        }
    }
    end_word(&mut segments, &mut word, &mut quoted);
    segments.retain(|segment| !segment.words.is_empty());
    segments
}

/// A heredoc's body is input, not commands.
fn without_heredocs(command: &str) -> String {
    let mut out = String::with_capacity(command.len());
    let mut until: Option<String> = None;
    for line in command.lines() {
        if let Some(end) = &until {
            if line.trim() == end {
                until = None;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if let Some((_, after)) = line.split_once("<<")
            && !after.starts_with('<')
        {
            let mark: String = after
                .trim_start_matches(['-', ' '])
                .trim_start_matches(['\'', '"', '\\'])
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !mark.is_empty() {
                until = Some(mark);
            }
        }
    }
    out
}

/// Test runners that are programs of their own, also behind `npx`, `uv run`
/// and similar.
const RUNNERS: &[&str] = &[
    "pytest",
    "py.test",
    "jest",
    "vitest",
    "mocha",
    "ava",
    "rspec",
    "phpunit",
    "ctest",
    "tox",
    "nox",
    "gotestsum",
    "unittest",
    "cargo-nextest",
];
/// Programs with a `test` subcommand or script.
const TOOLS: &[&str] = &[
    "cargo",
    "go",
    "bun",
    "npm",
    "npx",
    "bunx",
    "pnpm",
    "yarn",
    "deno",
    "mix",
    "make",
    "just",
    "task",
    "swift",
    "dotnet",
    "gradle",
    "gradlew",
    "mvn",
    "mvnw",
    "flutter",
    "dart",
    "zig",
    "xcodebuild",
    "sbt",
    "lein",
    "bazel",
    "bazelisk",
    "rake",
    "bundle",
    "composer",
    "nx",
    "turbo",
    "buck2",
    "playwright",
    "poetry",
    "uv",
    "rails",
];

/// When a command runs tests, how many of its words name the runner.
fn test_runner(words: &[String]) -> Option<usize> {
    let first = program(words.first()?);
    if words.iter().any(|word| word == "--no-run")
        || words
            .iter()
            .take(3)
            .any(|word| matches!(word.as_str(), "install" | "add" | "remove" | "i"))
    {
        return None;
    }
    if first == "node" {
        return words
            .iter()
            .position(|word| word == "--test")
            .map(|at| at + 1);
    }
    let launches = TOOLS.contains(&first)
        || first.starts_with("python")
        || matches!(first, "poetry" | "uv" | "coverage");
    if let Some(at) = words
        .iter()
        .take(if launches { 5 } else { 1 })
        .position(|word| RUNNERS.contains(&program(word)))
    {
        return Some(at + 1);
    }
    if !TOOLS.contains(&first) {
        return None;
    }
    words
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, word)| !word.starts_with(['-', '+']))
        .take(4)
        .find(|(_, word)| {
            matches!(word.as_str(), "test" | "tests" | "nextest")
                || word.starts_with("test:")
                || word.ends_with(":test")
        })
        .map(|(at, _)| at + 1)
}

fn changes_only_output(word: &str) -> bool {
    matches!(
        word,
        "-q" | "-v" | "-vv" | "--quiet" | "--verbose" | "--nocapture" | "--" | "run"
    ) || word.starts_with("--color")
        || word.starts_with("--reporter")
        || word.starts_with("--tb")
}

fn is_lookup(segment: &Segment) -> bool {
    if segment.writes {
        return false;
    }
    let words = &segment.words;
    let has = |flag: &str| words.iter().any(|word| word == flag);
    let second = words
        .iter()
        .skip(1)
        .find(|word| !word.starts_with('-'))
        .map(String::as_str);
    match program(&words[0]) {
        "ls" | "cat" | "head" | "tail" | "awk" | "grep" | "egrep" | "rg" | "ag" | "fd" | "tree"
        | "wc" | "pwd" | "echo" | "printf" | "which" | "type" | "file" | "stat" | "du" | "df"
        | "printenv" | "date" | "whoami" | "uname" | "sort" | "uniq" | "cut" | "tr" | "diff"
        | "less" | "jq" | "basename" | "dirname" | "realpath" | "readlink" | "[" | "[["
        | "test" | "true" | "sleep" | "nl" | "ps" | "column" | "bat" | "xxd" | "hexdump"
        | "strings" | "export" | "set" | "wait" | "exit" => true,
        "sed" => !words
            .iter()
            .any(|word| word.starts_with("-i") || word == "--in-place"),
        "find" => !has("-exec") && !has("-delete") && !has("-execdir"),
        "git" => matches!(
            second,
            Some(
                "status"
                    | "diff"
                    | "log"
                    | "show"
                    | "rev-parse"
                    | "blame"
                    | "ls-files"
                    | "describe"
                    | "grep"
                    | "ls-remote"
                    | "merge-base"
                    | "shortlog"
                    | "cat-file"
            )
        ),
        "gh" => words.iter().skip(1).any(|word| {
            matches!(
                word.as_str(),
                "view" | "list" | "diff" | "checks" | "status"
            )
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn purpose(command: &str) -> Purpose {
        shape(command).purpose
    }

    #[test]
    fn test_commands_are_recognised_behind_wrappers_pipes_and_shells() {
        for command in [
            "cargo test -p zuse-engine --lib",
            "cargo +nightly nextest run",
            "cd /repo && RUST_LOG=off cargo test 2>&1 | tail -20",
            "bash -lc 'cd web && npm test -- --run'",
            "/bin/zsh -lc \"pytest -q tests/test_cart.py\"",
            "timeout 60 go test ./...",
            "npx vitest run src/cart",
            "uv run pytest",
            "python3 -m pytest tests",
            "pnpm run test:unit",
            "./gradlew :app:test",
            "node --test src/a.test.ts",
            "make build && make test",
            "./node_modules/.bin/jest",
        ] {
            assert_eq!(purpose(command), Purpose::Tests, "{command}");
        }
    }

    #[test]
    fn commands_that_only_mention_tests_are_not_test_runs() {
        for command in [
            "npm install --save-dev jest",
            "pip install pytest",
            "cargo test --no-run",
            "mkdir -p test",
            "git commit -m 'cargo test passes'",
            "cat > run.sh <<'EOF'\ncargo test\nEOF",
            "cargo build",
        ] {
            assert_eq!(purpose(command), Purpose::Command, "{command}");
        }
    }

    #[test]
    fn reading_is_a_lookup_until_something_is_written() {
        for command in [
            "ls -la && git status --short",
            "rg 'cargo test' src | head -5",
            "cd crates && cat Cargo.toml 2>/dev/null",
            "sed -n 1,40p src/lib.rs",
            "find . -name '*.rs'",
            "git diff HEAD~1 -- src",
        ] {
            assert_eq!(purpose(command), Purpose::Lookup, "{command}");
        }
        for command in [
            "echo hi > notes.txt",
            "sed -i s/a/b/ src/lib.rs",
            "find . -name '*.orig' -delete",
            "git push",
        ] {
            assert_eq!(purpose(command), Purpose::Command, "{command}");
        }
    }

    #[test]
    fn a_wider_run_covers_a_narrower_one_in_the_same_folder() {
        let covers = |later: &str, earlier: &str| shape(later).covers(&shape(earlier));
        assert!(covers("cargo test", "cargo test cart 2>&1 | tail -5"));
        assert!(covers("pytest -q", "pytest tests/test_cart.py"));
        assert!(covers("cargo build", "cargo build"));
        assert!(!covers("cargo test cart", "cargo test"));
        assert!(!covers("cargo test -p a", "cargo test -p b"));
        assert!(!covers("cd a && npm test", "cd b && npm test"));
        assert!(!covers("npm test", "cargo test"));
        assert!(!covers("cargo build", "cargo build --release"));
    }
}
