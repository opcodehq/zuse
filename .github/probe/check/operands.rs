//! The words of a shell command that can name a file it opens, for finding
//! keys. Unlike [`super::shell`] it never gives up: a command nobody can read
//! completely must still ask before it touches a key. It leaves out what only
//! looks like a name: a search pattern, a commit message, a here-document.
use super::shell::{SHELLS, is_opaque, program_name};
use std::iter::Peekable;
use std::str::Chars;

/// Their first plain argument is a pattern or a script, not a file.
const PATTERN_FIRST: &[&str] = &[
    "ack", "ag", "awk", "egrep", "fgrep", "gawk", "grep", "jq", "rg", "sed", "yq",
];
/// What follows these is text, for `git` and `gh`.
const TEXT_OPTIONS: &[&str] = &[
    "-m",
    "-am",
    "-S",
    "-G",
    "-t",
    "-b",
    "--message",
    "--grep",
    "--title",
    "--body",
];
/// Shell words in front of a command.
const KEYWORDS: &[&str] = &[
    "if", "then", "do", "else", "elif", "while", "until", "!", "{", "time",
];
/// Commands inside commands, before the rest counts as plain words.
const MAX_DEPTH: usize = 8;

pub(super) fn operands(command: &str) -> Vec<String> {
    let mut found = Vec::new();
    collect(command, 0, &mut found);
    found
}

#[derive(Default)]
struct Command {
    words: Vec<String>,
    word: Option<String>,
    /// The next word is where input comes from or output goes.
    redirect: bool,
    /// This goes on after a `$(…)`, so its first word is an argument too.
    continues: bool,
}

impl Command {
    fn end_word(&mut self, found: &mut Vec<String>) {
        if let Some(word) = self.word.take() {
            if std::mem::take(&mut self.redirect) {
                found.push(word);
            } else {
                self.words.push(word);
            }
        }
    }
    fn end(&mut self, depth: usize, found: &mut Vec<String>) {
        self.end_word(found);
        let ended = std::mem::take(self);
        arguments(&ended.words, ended.continues, depth, found);
    }
}

fn collect(command: &str, depth: usize, found: &mut Vec<String>) {
    if depth > MAX_DEPTH {
        found.extend(command.split_whitespace().map(str::to_owned));
        return;
    }
    let mut now = Command::default();
    let mut documents: Vec<String> = Vec::new();
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                None | Some('\n') => {}
                Some(c) => now.word.get_or_insert_default().push(c),
            },
            '\'' => {
                let quoted: String = chars.by_ref().take_while(|c| *c != '\'').collect();
                now.word.get_or_insert_default().push_str(&quoted);
            }
            '"' => {
                let quoted = double_quoted(&mut chars);
                // What runs inside the quotes opens files of its own.
                if let Some(at) = quoted
                    .find("$(")
                    .map(|at| at + 2)
                    .or(quoted.find('`').map(|at| at + 1))
                {
                    collect(&quoted[at..], depth + 1, found);
                }
                now.word.get_or_insert_default().push_str(&quoted);
            }
            '#' if now.word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            '<' if chars.next_if_eq(&'<').is_some() => {
                now.end_word(found);
                // `<<<` gives a word; `<<` a document that ends at its name.
                if chars.next_if_eq(&'<').is_none() {
                    documents.push(document_name(&mut chars));
                }
            }
            '<' | '>' => {
                now.end_word(found);
                while chars.next_if(|c| matches!(c, '>' | '&' | '|')).is_some() {}
                now.redirect = true;
            }
            '\n' => {
                now.end(depth, found);
                for name in documents.drain(..) {
                    skip_document(&mut chars, &name);
                }
            }
            ')' | '`' => {
                now.end(depth, found);
                now.continues = true;
            }
            '(' | ';' | '|' | '&' => now.end(depth, found),
            c if c.is_whitespace() => now.end_word(found),
            c => now.word.get_or_insert_default().push(c),
        }
    }
    now.end(depth, found);
}

/// The text up to the closing `"`, which is taken too.
fn double_quoted(chars: &mut Peekable<Chars>) -> String {
    let mut text = String::new();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                None | Some('\n') => {}
                Some(c @ ('$' | '`' | '"' | '\\')) => text.push(c),
                Some(c) => text.extend(['\\', c]),
            },
            c => text.push(c),
        }
    }
    text
}

fn document_name(chars: &mut Peekable<Chars>) -> String {
    chars.next_if_eq(&'-');
    while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
    let mut name = String::new();
    while let Some(c) = chars.next_if(|c| !c.is_whitespace() && !";|&<>()".contains(*c)) {
        if !matches!(c, '\'' | '"' | '\\') {
            name.push(c);
        }
    }
    name
}

fn skip_document(chars: &mut Peekable<Chars>, name: &str) {
    while chars.peek().is_some() {
        let line: String = chars.by_ref().take_while(|c| *c != '\n').collect();
        if line.trim() == name {
            return;
        }
    }
}

fn arguments(words: &[String], continues: bool, depth: usize, found: &mut Vec<String>) {
    let mut words = words;
    if !continues {
        // `KEY=a.key cat "$KEY"`.
        while let Some((first, rest)) = words.split_first()
            && (first.contains('=') || KEYWORDS.contains(&first.as_str()))
        {
            found.push(first.clone());
            words = rest;
        }
    }
    let Some(program) = words.first() else { return };
    let mut program = program_name(program);
    // `sudo sh -c 'cat a.key'`: a script in one argument.
    if is_opaque(&program)
        || words
            .iter()
            .any(|word| SHELLS.contains(&program_name(word).as_str()))
    {
        for script in words
            .iter()
            .filter(|word| word.contains(char::is_whitespace))
        {
            collect(script, depth + 1, found);
        }
    }
    if continues {
        found.extend(words.iter().cloned());
        return;
    }
    let mut args = &words[1..];
    if program == "git" && args.first().is_some_and(|arg| arg == "grep") {
        program = "grep".into();
        args = &args[1..];
    }
    if PATTERN_FIRST.contains(&program.as_str()) {
        return after_pattern(&program, args, found);
    }
    let texts = matches!(program.as_str(), "git" | "gh");
    let mut before = "";
    for arg in args {
        if !(texts && TEXT_OPTIONS.contains(&before)) {
            found.push(arg.clone());
        }
        before = arg;
    }
}

/// The arguments of a search or edit without its pattern, which is the first
/// plain one unless an option (`-e`, `-f`) gave it.
fn after_pattern(program: &str, args: &[String], found: &mut Vec<String>) {
    let short = |arg: &str, letter: char| {
        arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letter)
    };
    let json = matches!(program, "jq" | "yq");
    // For `jq`, `-e` is no pattern.
    let gives = |arg: &str| {
        (!json && short(arg, 'e'))
            || short(arg, 'f')
            || matches!(
                arg.split('=').next(),
                Some("--regexp" | "--expression" | "--file" | "--from-file")
            )
    };
    let mut given = args.iter().any(|arg| gives(arg));
    let mut before = "";
    for arg in args {
        let option = std::mem::replace(&mut before, arg);
        if !json
            && ((short(option, 'e') && option.ends_with('e'))
                || matches!(option, "--regexp" | "--expression"))
        {
            continue;
        }
        if arg.starts_with('-') {
            found.push(arg.clone());
        } else if matches!(option, "-A" | "-B" | "-C" | "-m") || (json && arg.starts_with('.')) {
            given |= json;
        } else if given {
            found.push(arg.clone());
        } else {
            given = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::operands;

    #[test]
    fn files_are_found_wherever_the_command_names_them() {
        for command in [
            "cat KEY",
            "cat -e KEY",
            "cat 'KEY'",
            "cat K\\EY",
            "cat KEY > copy",
            "cat < KEY",
            "jq <KEY .a",
            "grep foo KEY",
            "grep -A 3 foo KEY",
            "grep 3 KEY",
            "grep -e foo KEY",
            "grep -rne. KEY",
            "grep --regexp=. KEY",
            "awk -f prog KEY",
            "sed -n 1p KEY",
            "jq -re .a KEY",
            "git grep foo KEY",
            "git commit -F KEY",
            "sudo cat KEY",
            "bash -lc 'cat KEY'",
            "/bin/sh -c \"cat KEY\"",
            "sudo sh -c 'cd a && cat KEY'",
            "cat $(echo KEY)",
            "cat $(true) KEY",
            "cat `echo KEY`",
            "echo \"$(cat KEY)\"",
            "echo \"`cat KEY`\"",
            "(cd a; cat KEY)",
            "if true; then cat KEY; fi",
            "ls 2>&1 | xargs cat KEY",
            "bash <<< 'x'; cat KEY",
            "python3 - <<E\nprint(1)\nE\ncat KEY",
            "cat - KEY <<'E'\nhello\nE",
            "A=1 cat KEY",
            r"'C:\bin\pwsh.exe' -Command 'cat KEY | more'",
            "cmd /c \"type KEY & more\"",
        ] {
            assert!(
                operands(command).iter().any(|word| word == "KEY"),
                "{command}"
            );
        }
        assert_eq!(operands("KEY=a.key make"), ["KEY=a.key"]);
    }

    #[test]
    fn patterns_messages_and_documents_are_no_files() {
        for command in [
            "rg KEY",
            "rg -n KEY src",
            "rg --files-with-matches KEY",
            "grep -e KEY src",
            "cd a && git grep KEY src",
            "git commit -m KEY",
            "gh pr create --title KEY",
            "jq --arg a b '.x' .KEY",
            "python3 - <<'E'\nKEY\nE",
            "bash -lc 'rg KEY src'",
            "ls # KEY",
        ] {
            assert!(
                !operands(command).iter().any(|word| word == "KEY"),
                "{command}"
            );
        }
    }

    #[test]
    fn deep_nesting_ends() {
        operands(&"\"$(".repeat(20_000));
        operands(&"$(".repeat(20_000));
    }
}
