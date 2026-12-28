//! `gh pr create` on a cloud computer opens the pull request as the user's
//! Settings → Git & pull requests say, whatever flags the agent passed.
use std::ffi::OsString;
use std::path::Path;
use zuse_protocol::pull_request_settings::with_open_in_zuse;

/// Lines the broker adds to its answer for the managed gh.
pub(super) const DRAFT_KEY: &str = "zuse_open_as_draft=";
pub(super) const CHAT_URL_KEY: &str = "zuse_chat_url=";
pub(super) const APP_REFUSAL_KEY: &str = "zuse_app_refusal=";

/// Arguments Linux accepts are at most 128 KiB each.
const MAX_BODY: usize = 100 * 1024;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Settings {
    draft: bool,
    chat_url: Option<String>,
    app_refusal: Option<String>,
}

impl Settings {
    pub(super) fn read(response: &[u8]) -> Self {
        let text = std::str::from_utf8(response).unwrap_or_default();
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key))
                .map(str::to_owned)
        };
        Self {
            draft: field(DRAFT_KEY).is_some(),
            chat_url: field(CHAT_URL_KEY),
            app_refusal: field(APP_REFUSAL_KEY),
        }
    }
}

pub(super) fn is_create(args: &[OsString]) -> bool {
    args.first().is_some_and(|a| a == "pr")
        && args.get(1).is_some_and(|a| a == "create" || a == "new")
}

/// Long flags of `gh pr create` that take the next argument as their value.
const VALUE_FLAGS: &[&str] = &[
    "--assignee",
    "--base",
    "--body",
    "--body-file",
    "--head",
    "--label",
    "--milestone",
    "--project",
    "--recover",
    "--repo",
    "--reviewer",
    "--template",
    "--title",
];
/// The same, as short flags.
const VALUE_SHORTS: &str = "aBbFHlmpRrTt";

/// The arguments to run, and what to tell the agent on stderr. `read` returns
/// the text of a `--body-file`, or of stdin for `-`.
pub(super) fn arguments(
    args: &[OsString],
    settings: &Settings,
    read: impl Fn(&Path) -> Option<String>,
) -> (Vec<OsString>, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(code) = &settings.app_refusal {
        notes.push(format!(
            "Zuse: the user's settings open pull requests as Zuse, but Zuse's GitHub App has no access here ({code}), so this one is opened as the user. Tell the user."
        ));
    }
    let mut out: Vec<OsString> = args[..2].to_vec();
    let mut asked_draft = false;
    let mut in_browser = false;
    // Where the body is in `out`, and whether that names a file.
    let mut body: Option<(usize, bool)> = None;
    let mut rest = args[2..].iter();
    while let Some(arg) = rest.next() {
        let text = arg.to_str().unwrap_or_default();
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
            _ => (text, None),
        };
        if flag == "--draft" {
            asked_draft = !matches!(inline, Some("false" | "0" | "f" | "F" | "False" | "FALSE"));
            continue;
        }
        if flag.starts_with("--") {
            in_browser |= matches!(flag, "--web" | "--help");
            let is_body = matches!(flag, "--body" | "--body-file");
            match inline {
                Some(value) if is_body => {
                    out.push(flag.into());
                    out.push(value.into());
                    body = Some((out.len() - 1, flag == "--body-file"));
                }
                None if VALUE_FLAGS.contains(&flag) => {
                    out.push(arg.clone());
                    if let Some(value) = rest.next() {
                        out.push(value.clone());
                        if is_body {
                            body = Some((out.len() - 1, flag == "--body-file"));
                        }
                    }
                }
                _ => out.push(arg.clone()),
            }
            continue;
        }
        let Some(cluster) = text.strip_prefix('-').filter(|c| !c.is_empty()) else {
            out.push(arg.clone());
            continue;
        };
        // Short flags can share one dash, the last taking a value: `-dfb text`.
        let mut kept = String::new();
        let mut chars = cluster.char_indices();
        while let Some((at, c)) = chars.next() {
            if VALUE_SHORTS.contains(c) {
                if !kept.is_empty() {
                    out.push(format!("-{kept}").into());
                    kept.clear();
                }
                let joined = cluster[at + c.len_utf8()..].trim_start_matches('=');
                out.push(format!("-{c}").into());
                if !joined.is_empty() {
                    out.push(joined.into());
                } else if let Some(value) = rest.next() {
                    out.push(value.clone());
                } else {
                    break;
                }
                if matches!(c, 'b' | 'F') {
                    body = Some((out.len() - 1, c == 'F'));
                }
                break;
            }
            match c {
                'd' => asked_draft = true,
                _ => {
                    in_browser |= matches!(c, 'w' | 'h');
                    kept.push(c);
                }
            }
        }
        if !kept.is_empty() {
            out.push(format!("-{kept}").into());
        }
    }
    if in_browser {
        return (args.to_vec(), Vec::new());
    }
    if settings.draft {
        out.push("--draft".into());
        if !asked_draft {
            notes.push("Zuse: opened as a draft, as the user's settings say. `gh pr ready` changes this one.".into());
        }
    } else if asked_draft {
        notes.push("Zuse: opened ready for review, not as a draft, as the user's settings say. If the user asked for a draft here, run `gh pr ready --undo`.".into());
    }
    if let (Some(url), Some((at, is_file))) = (&settings.chat_url, body) {
        let text = if is_file {
            read(Path::new(&out[at]))
        } else {
            out[at].to_str().map(str::to_owned)
        };
        if let Some(text) = text {
            // Stdin is already read, so gh gets the text either way.
            let linked = with_open_in_zuse(&text, url);
            out[at - 1] = "--body".into();
            out[at] = if linked.len() <= MAX_BODY {
                linked
            } else {
                text
            }
            .into();
        }
    }
    (out, notes)
}

/// A `--body-file` as text. `None` leaves gh to read it and report why not.
pub(super) fn read_body(path: &Path) -> Option<String> {
    use std::io::Read;
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text).ok()?;
        return Some(text);
    }
    let size = std::fs::metadata(path).ok()?.len();
    (size <= MAX_BODY as u64)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://code.zuse.sh/app/?cloud-chat=w";

    fn run(args: &[&str], draft: bool, url: bool) -> (Vec<String>, Vec<String>) {
        let args: Vec<_> = ["pr", "create"]
            .iter()
            .chain(args)
            .map(OsString::from)
            .collect();
        let settings = Settings {
            draft,
            chat_url: url.then(|| URL.to_owned()),
            app_refusal: None,
        };
        let (out, notes) = arguments(&args, &settings, |path| {
            (path == Path::new("body.md") || path == Path::new("-")).then(|| "From a file".into())
        });
        (
            out[2..]
                .iter()
                .map(|a| a.to_str().unwrap().to_owned())
                .collect(),
            notes,
        )
    }

    #[test]
    fn ready_for_review_drops_a_draft_the_agent_chose() {
        for args in [
            &["--draft", "--title", "T"][..],
            &["-d", "--title", "T"],
            &["--draft=true", "--title", "T"],
        ] {
            let (out, notes) = run(args, false, false);
            assert_eq!(out, ["--title", "T"], "{args:?}");
            assert!(notes[0].contains("gh pr ready --undo"));
        }
        assert_eq!(run(&["-df"], false, false).0, ["-f"]);
        assert!(run(&["--title", "T"], false, false).1.is_empty());
        assert!(run(&["--draft=false"], false, false).1.is_empty());
    }

    #[test]
    fn draft_is_added_once() {
        assert_eq!(
            run(&["--title", "T"], true, false).0,
            ["--title", "T", "--draft"]
        );
        assert_eq!(run(&["-d", "-tT"], true, false).0, ["-t", "T", "--draft"]);
        assert_eq!(run(&["--web"], true, false).0, ["--web"]);
    }

    #[test]
    fn a_flag_inside_a_title_or_body_is_text() {
        let args = ["--title", "--draft", "--body", "-d"];
        assert_eq!(run(&args, false, false).0, args);
    }

    #[test]
    fn the_body_ends_with_a_link_to_the_chat() {
        let link = format!("[Open in Zuse]({URL})");
        for args in [
            &["--body", "Text"][..],
            &["--body=Text"],
            &["-b", "Text"],
            &["-bText"],
        ] {
            assert_eq!(
                run(args, false, true).0,
                ["--body".to_owned(), format!("Text\n\n{link}")],
                "{args:?}"
            );
        }
        for args in [&["--body-file", "body.md"][..], &["-F", "-"], &["-F-"]] {
            assert_eq!(
                run(args, false, true).0,
                ["--body".to_owned(), format!("From a file\n\n{link}")],
                "{args:?}"
            );
        }
        // gh reports a file it can't read; commits as the body are left alone.
        assert_eq!(run(&["-F", "gone.md"], false, true).0, ["-F", "gone.md"]);
        assert_eq!(run(&["--fill"], false, true).0, ["--fill"]);
    }

    #[test]
    fn the_brokers_answer_carries_the_settings() {
        let answer = format!(
            "username=a\npassword=b\n{DRAFT_KEY}1\n{CHAT_URL_KEY}{URL}\n{APP_REFUSAL_KEY}code\n\n"
        );
        assert_eq!(
            Settings::read(answer.as_bytes()),
            Settings {
                draft: true,
                chat_url: Some(URL.into()),
                app_refusal: Some("code".into()),
            }
        );
        assert_eq!(
            Settings::read(b"username=a\npassword=b\n\n"),
            Settings::default()
        );
    }

    #[test]
    fn both_names_of_the_command_count() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(is_create(&args(&["pr", "create"])) && is_create(&args(&["pr", "new"])));
        assert!(!is_create(&args(&["pr", "view"])) && !is_create(&args(&["issue", "create"])));
    }
}
