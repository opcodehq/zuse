//! Which programs a shell command runs, for matching command grants. It
//! understands plain commands joined by `;`, `&&`, `||`, `|` and newlines.
//! Anything that could hide another command (substitution, a here-document,
//! a wrapper such as `sudo` or `xargs`, a redirect into a file) is `None`:
//! only a grant for all commands covers those.

const OPAQUE: &[&str] = &[
    "!", "[[", "builtin", "busybox", "case", "chroot", "command", "coproc", "do", "doas", "done",
    "elif", "else", "env", "esac", "eval", "exec", "fi", "flock", "for", "function", "if",
    "ionice", "nice", "nohup", "parallel", "pkexec", "script", "select", "setsid", "source", ".",
    "ssh", "stdbuf", "strace", "sudo", "su", "then", "time", "timeout", "trap", "unshare", "until",
    "watch", "while", "xargs", "{", "}",
];
pub(super) const SHELLS: &[&str] = &["bash", "dash", "fish", "ksh", "sh", "zsh"];
/// These only move around or print, so another command decides.
const HARMLESS: &[&str] = &["cd", "echo", "printf", "pwd", "true", ":"];
/// Programs whose subcommand says what they do, and how many words name it.
const SUBCOMMANDS: &[(&str, usize)] = &[
    ("apt", 1),
    ("aws", 2),
    ("brew", 1),
    ("bun", 1),
    ("cargo", 1),
    ("docker", 1),
    ("gcloud", 2),
    ("gh", 2),
    ("git", 1),
    ("go", 1),
    ("kubectl", 1),
    ("npm", 1),
    ("pip", 1),
    ("pnpm", 1),
    ("systemctl", 1),
    ("terraform", 1),
    ("uv", 1),
    ("yarn", 1),
];

#[derive(Default)]
struct Word {
    text: String,
    /// A variable or pattern: what it becomes is unknown.
    expands: bool,
    quoted: bool,
}

/// The program a word names, as the lists here spell it: `/usr/bin/sudo` runs
/// `sudo`, and `C:\Windows\System32\cmd.exe` runs `cmd`.
pub(super) fn program_name(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

/// Programs that run whatever follows them, or shell syntax we don't follow.
pub(super) fn is_opaque(program: &str) -> bool {
    OPAQUE.contains(&program)
        // Windows has its own.
        || matches!(
            program,
            "cmd"
                | "iex"
                | "invoke-expression"
                | "powershell"
                | "pwsh"
                | "saps"
                | "start"
                | "start-process"
        )
}

/// The command families `command` runs, each once, or `None` when it can't be
/// told for sure. Never empty.
pub(super) fn programs(command: &str) -> Option<Vec<String>> {
    let mut found: Vec<String> = Vec::new();
    for words in simple_commands(command)? {
        for program in family(&words)? {
            if !found.contains(&program) {
                found.push(program);
            }
        }
    }
    if found
        .iter()
        .any(|program| !HARMLESS.contains(&program.as_str()))
    {
        found.retain(|program| !HARMLESS.contains(&program.as_str()));
    }
    (!found.is_empty()).then_some(found)
}

fn family(words: &[Word]) -> Option<Vec<String>> {
    let program = words.first()?;
    let name = program.text.as_str();
    let base = program_name(name);
    let base = base.as_str();
    // `NAME=value` in front changes how the next command is found or run.
    if program.expands || base.is_empty() || is_opaque(base) || name.contains('=') {
        return None;
    }
    let args = &words[1..];
    // PowerShell runs a block: `ForEach-Object { … }`.
    if args
        .iter()
        .any(|arg| !arg.quoted && arg.text.starts_with('{') && !arg.text.contains('}'))
    {
        return None;
    }
    if SHELLS.contains(&base) {
        // `bash -lc '…'`, as some agents wrap every command.
        return match args {
            [flag, script] if matches!(flag.text.as_str(), "-c" | "-lc") && !script.expands => {
                programs(&script.text)
            }
            _ => None,
        };
    }
    if base == "find"
        && args.iter().any(|arg| {
            matches!(
                arg.text.as_str(),
                "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete"
            )
        })
    {
        return None;
    }
    // This one sets a variable, such as `PATH`.
    if base == "printf" && args.iter().any(|arg| arg.text.starts_with("-v")) {
        return None;
    }
    let Some((_, depth)) = SUBCOMMANDS.iter().find(|(known, _)| *known == base) else {
        return Some(vec![name.to_owned()]);
    };
    // `git -C <folder> show` is `git show`.
    let args = match args {
        [flag, _, rest @ ..] if base == "git" && flag.text == "-C" => rest,
        args => args,
    };
    let runs_script = args
        .first()
        .is_some_and(|arg| matches!(arg.text.as_str(), "run" | "exec" | "x"));
    let depth = if runs_script && matches!(base, "bun" | "npm" | "pnpm" | "yarn") {
        2
    } else {
        *depth
    };
    let mut family = name.to_owned();
    for at in 0..depth {
        let word = args.get(at)?;
        // An option here could change what runs (`git -c alias.x=…`).
        if word.expands || word.text.starts_with('-') || word.text.is_empty() {
            return None;
        }
        family.push(' ');
        family.push_str(&word.text);
    }
    Some(vec![family])
}

fn simple_commands(command: &str) -> Option<Vec<Vec<Word>>> {
    let mut commands: Vec<Vec<Word>> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                '\n' => {}
                escaped => {
                    let word = word.get_or_insert_default();
                    word.text.push(escaped);
                    word.quoted = true;
                }
            },
            '\'' => {
                let word = word.get_or_insert_default();
                word.quoted = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.text.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                word.quoted = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        // Only these are escaped here; the rest keep the `\`.
                        '\\' => match chars.next()? {
                            '\n' => {}
                            c @ ('$' | '`' | '"' | '\\') => word.text.push(c),
                            c => word.text.extend(['\\', c]),
                        },
                        '$' => {
                            plain_variable(chars.peek())?;
                            word.expands = true;
                            word.text.push('$');
                        }
                        c => word.text.push(c),
                    }
                }
            }
            '$' => {
                plain_variable(chars.peek())?;
                let word = word.get_or_insert_default();
                word.expands = true;
                word.text.push('$');
            }
            '`' | '(' | ')' => return None,
            '#' if word.is_none() => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '<' => {
                // Here-documents and process substitution.
                if matches!(chars.peek(), Some('<' | '(' | '>' | '&')) {
                    return None;
                }
                end_before_redirect(&mut word, &mut words);
                if words.is_empty() {
                    return None;
                }
                // `git < status push` runs `git push`.
                redirect_target(&mut chars)?;
            }
            '>' => {
                end_before_redirect(&mut word, &mut words);
                discards_output(&mut chars)?;
            }
            '&' if chars.peek() == Some(&'>') => {
                chars.next();
                words.extend(word.take());
                discards_output(&mut chars)?;
            }
            ';' | '\n' | '|' | '&' => {
                words.extend(word.take());
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            ' ' | '\t' => words.extend(word.take()),
            // Other blanks are part of a word to the shell, unlike they look.
            c if c.is_whitespace() || c.is_control() => return None,
            c => {
                let word = word.get_or_insert_default();
                word.expands |= matches!(c, '*' | '?' | '[' | '~' | '{');
                word.text.push(c);
            }
        }
    }
    words.extend(word.take());
    if !words.is_empty() {
        commands.push(words);
    }
    Some(commands)
}

/// After `$`: a variable's value is one argument; `$(…)`, `${…}` and `$'…'`
/// can do more.
fn plain_variable(next: Option<&char>) -> Option<()> {
    (!matches!(next, Some('(' | '{' | '\'' | '['))).then_some(())
}

/// Ends the word in front of `<` or `>`. A number there (`2>`) names a stream;
/// it is no argument.
fn end_before_redirect(word: &mut Option<Word>, words: &mut Vec<Word>) {
    if let Some(word) = word.take()
        && (word.quoted || !word.text.chars().all(|c| c.is_ascii_digit()))
    {
        words.push(word);
    }
}

/// Takes the file after `<`, which is no argument. None unless it is plain.
fn redirect_target(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<()> {
    while chars.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
    let mut any = false;
    while let Some(c) =
        chars.next_if(|c| !matches!(c, ' ' | '\t' | '\n' | ';' | '|' | '&' | '<' | '>'))
    {
        if matches!(c, '\'' | '"' | '\\' | '$' | '`' | '(' | ')')
            || c.is_whitespace()
            || c.is_control()
        {
            return None;
        }
        any = true;
    }
    any.then_some(())
}

/// After `>`: only `/dev/null` and another stream (`2>&1`) change no file.
fn discards_output(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<()> {
    if chars.peek() == Some(&'>') {
        chars.next();
    }
    while matches!(chars.peek(), Some(' ' | '\t')) {
        chars.next();
    }
    let mut target = String::new();
    while let Some(c) = chars.peek() {
        if c.is_whitespace() || matches!(c, ';' | '|' | ')') || (*c == '&' && !target.is_empty()) {
            break;
        }
        target.push(*c);
        chars.next();
    }
    matches!(target.as_str(), "/dev/null" | "&1" | "&2").then_some(())
}

#[cfg(test)]
mod tests {
    use super::programs;

    #[test]
    fn plain_commands_name_their_families() {
        for (command, expected) in [
            ("cargo test -p api", vec!["cargo test"]),
            (
                "cd /repo && git show HEAD:a.rs | sed -n '1,20p'",
                vec!["git show", "sed"],
            ),
            ("git -C /repo log --oneline 2>/dev/null", vec!["git log"]),
            ("ls -la > /dev/null 2>&1; ls", vec!["ls"]),
            ("ls &>/dev/null", vec!["ls"]),
            ("gh pr view 12 --json title", vec!["gh pr view"]),
            ("npm run build", vec!["npm run build"]),
            (
                "/bin/zsh -lc 'git status && rg \"a;b\" src'",
                vec!["git status", "rg"],
            ),
            ("rg \"$NAME\" src # look\nwc -l a", vec!["rg", "wc"]),
            ("cd /tmp && echo done", vec!["cd", "echo"]),
            ("sort < names.txt", vec!["sort"]),
            ("git < status push", vec!["git push"]),
            ("git 0<status push", vec!["git push"]),
            ("sort <names.txt | uniq", vec!["sort", "uniq"]),
            ("/usr/bin/git push", vec!["/usr/bin/git push"]),
            ("rg \"end$\" src", vec!["rg"]),
            ("mkdir {a,b}", vec!["mkdir"]),
            ("git.exe push", vec!["git.exe push"]),
            (r#"bash -c "echo \'; rm a; echo \'""#, vec!["rm"]),
        ] {
            assert_eq!(programs(command).unwrap(), expected, "{command}");
        }
    }

    #[test]
    fn commands_that_can_hide_another_have_no_family() {
        for command in [
            "",
            "git show $(rm -rf ~)",
            "git show `id`",
            "echo \"$(id)\"",
            "echo \"`id`\"",
            "python3 - <<'E'\nprint(1)\nE",
            "diff <(ls a) <(ls b)",
            "(cd a; ls)",
            "ls > out.txt",
            "ls >> ~/.bashrc",
            "ls 2>errors",
            "sudo ls",
            "xargs rm < list",
            "env A=1 ls",
            "PATH=/evil git status",
            "$TOOL run",
            "g* status",
            "git -c core.pager=evil show",
            "git --exec-path=/evil show",
            "bash script.sh",
            "bash -c \"$SCRIPT\"",
            "find . -name a -exec rm {} +",
            "find . -delete",
            "for f in a b; do rm $f; done",
            "ls ${X:-a}",
            "echo 'open",
            "PATH+=:/evil git status",
            "printf -v PATH /evil; git status",
            "< sed rm a",
            "git < 'status' push",
            "git <",
            "/usr/bin/sudo ls",
            "./tools/env ls",
            "/usr/bin/find . -delete",
            "/usr/bin/git -c core.pager=evil show",
            "flock lock rm a",
            r"'C:\Windows\System32\cmd.exe' /c 'del a'",
            "PowerShell.exe -Command 'Remove-Item a'",
            "Get-ChildItem | ForEach-Object { Remove-Item $_ }",
            "Get-ChildItem | % {Remove-Item $_}",
            "iex 'Remove-Item a'",
            "ls \u{a0}#; rm a",
            "ls \r#; rm a",
        ] {
            assert_eq!(programs(command), None, "{command}");
        }
    }
}
