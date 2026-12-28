//! The text a person copies out of the app when something went wrong: the
//! recent part of the app's own log files, reduced to what is safe to hand
//! over, under a short header. Pure: the caller reads the files and the
//! clock, so the desktop, a phone bridge and a test build the same bundle.
//!
//! The bundle leaves the person's device, so it is built by keeping, not by
//! removing. From each log line it keeps the time, the level, the module that
//! logged, and the fields whose name is listed here and whose value is a
//! number or an id-shaped word. Everything else is dropped: the sentence of
//! the line, every other field, quoted text, paths, file names, URLs and
//! error text. A panic keeps the names of the functions on its stack.
//!
//! What this guarantees: a value is in a bundle only if it stood directly
//! after one of the listed names and is a number, or at most 128 letters,
//! digits, `_`, `:` and `-`. What it cannot rule out, because the log file is
//! text: one such word that a person typed, if the app logged their text
//! outside quotes and it read `<listed name>=<word>`. The rule in
//! `line.rs` (never log text) is what closes that.
//!
//! The desktop keeps one file per launch and the previous one
//! (`zuse-headed.log`, `zuse-headed.log.old`); pass both, oldest first.

use crate::{Event, reference::ref_of};

/// What the app knows about itself. Ids and versions only.
#[derive(Clone, Debug, Default)]
pub struct About<'a> {
    pub app: &'a str,
    pub version: &'a str,
    pub os: &'a str,
    /// The workspaces open in the app.
    pub workspaces: &'a [&'a str],
    /// The messages the bundle is about: the failed one, or the recent ones.
    pub messages: &'a [&'a str],
}

/// The most a bundle holds; the newest lines win.
pub const MAX_BYTES: usize = 256 * 1024;

/// Fields kept when their value is an id-shaped word.
pub const WORDS: &[&str] = &[
    "event",
    "workspace",
    "session",
    "message_id",
    "ref",
    "command",
    "command_id",
    "request",
    "operation",
    "turn",
    "code",
    "error_code",
    "reason",
    "state",
    "phase",
    "method",
    "outcome",
    "stage",
    "kind",
    "lane",
    "category",
    "role",
    "site",
];
/// Fields kept when their value is a number; also every name ending `_ms`.
pub const NUMBERS: &[&str] = &[
    "status",
    "attempt",
    "repeats",
    "generation",
    "bytes",
    "size",
    "count",
];
/// A route template (`/v1/cloud/workspaces/{id}/task-commands`), kept when
/// it is lowercase letters, digits, `/ _ - { }` only: no dot, so no file name.
const ROUTE: &str = "route";
const LEVELS: &[&str] = &["TRACE", "DEBUG", "INFO", "WARN", "ERROR"];

fn word(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'-'))
}

fn number(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    (1..=20).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn route(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 200
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase()
                || byte.is_ascii_digit()
                || matches!(byte, b'/' | b'_' | b'-' | b'{' | b'}')
        })
}

fn kept(name: &str, value: &str) -> bool {
    WORDS.contains(&name) && word(value)
        || (NUMBERS.contains(&name) || name.ends_with("_ms")) && number(value)
        || name == ROUTE && route(value)
}

fn name_at(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
    {
        return None;
    }
    let end = bytes
        .iter()
        .position(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.')))
        .unwrap_or(bytes.len());
    (bytes.get(end) == Some(&b'=')).then_some(end)
}

/// The `name=value` pairs at the start of `text`, until the first thing that
/// is not one. Returns the kept pairs and what is left.
fn pairs<'a>(mut text: &'a str, in_span: bool, out: &mut Vec<(&'a str, &'a str)>) -> &'a str {
    loop {
        text = text.trim_start();
        let Some(end) = name_at(text) else {
            return text;
        };
        let name = &text[..end];
        let rest = &text[end + 1..];
        let (value, after) = match rest.strip_prefix('"') {
            Some(quoted) => {
                let mut close = None;
                let mut escaped = false;
                for (index, character) in quoted.char_indices() {
                    match character {
                        _ if escaped => escaped = false,
                        '\\' => escaped = true,
                        '"' => {
                            close = Some(index);
                            break;
                        }
                        _ => {}
                    }
                }
                match close {
                    Some(close) => (&quoted[..close], &quoted[close + 1..]),
                    // An unclosed quote: nothing after it can be trusted.
                    None => return "",
                }
            }
            None => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let token = &rest[..end];
                // The last field of a span is followed by `}:`.
                let value = match in_span {
                    true => token
                        .strip_suffix("}:")
                        .or(token.strip_suffix('}'))
                        .unwrap_or(token),
                    false => token,
                };
                (value, &rest[value.len()..])
            }
        };
        if kept(name, value) && out.len() < 40 {
            out.push((name, value));
        }
        text = after;
    }
}

/// One log line reduced to what may leave the device, or `None` when nothing
/// of it may. `stamp` is the line's own timestamp.
fn reduce(line: &str, stamp: &str) -> Option<String> {
    let rest = line[stamp.len()..].trim_start();
    let (level, mut rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    if !LEVELS.contains(&level) {
        return None;
    }
    let mut fields = Vec::new();
    // Spans come first: `name{field=value …}: `.
    loop {
        rest = rest.trim_start();
        let name_end = rest
            .bytes()
            .position(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.')))
            .unwrap_or(rest.len());
        if name_end == 0 || rest.as_bytes().get(name_end) != Some(&b'{') {
            break;
        }
        let after = pairs(&rest[name_end + 1..], true, &mut fields);
        match after.strip_prefix("}:") {
            Some(after) => rest = after,
            None => return finish(stamp, level, "", false, &fields),
        }
    }
    // Then the module that logged, a path of Rust names.
    let mut target = "";
    if let Some((first, after)) = rest.split_once(": ")
        && !first.is_empty()
        && first
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':'))
    {
        target = first;
        rest = after;
    }
    // Then the sentence, which is dropped, up to the first field.
    let mut words = rest;
    loop {
        words = words.trim_start();
        if words.is_empty() || name_at(words).is_some() {
            break;
        }
        words = &words[words.find(char::is_whitespace).unwrap_or(words.len())..];
    }
    pairs(words, false, &mut fields);
    // A line written through `line::emit` names a known event; its sentence is fixed.
    let event = fields
        .iter()
        .any(|(name, value)| *name == "event" && Event::parse(value).is_some());
    finish(stamp, level, target, event, &fields)
}

fn finish(
    stamp: &str,
    level: &str,
    target: &str,
    event: bool,
    fields: &[(&str, &str)],
) -> Option<String> {
    if target.is_empty() && fields.is_empty() {
        return None;
    }
    let mut out = format!("{stamp} {level:<5}");
    if !target.is_empty() {
        out.push(' ');
        out.push_str(target);
    }
    if event {
        out.push_str(" message event");
    }
    for (name, value) in fields {
        out.push_str(&format!(" {name}={value}"));
    }
    Some(out)
}

/// A frame of a panic's stack: `   3: zuse_engine::submit::send`.
fn frame(line: &str) -> Option<&str> {
    let (index, symbol) = line.trim().split_once(": ")?;
    let named = !symbol.is_empty()
        && symbol.len() <= 200
        && symbol.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'<' | b'>' | b'$')
        });
    (number(index) && named && symbol.contains("::")).then_some(line.trim())
}

fn plain(value: &str) -> &str {
    let fine = (1..=64).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b' ' | b'.' | b'_' | b'-' | b'(' | b')')
        });
    if fine { value } else { "?" }
}

fn time(value: &str) -> &str {
    let fine = (1..=40).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_digit() || matches!(byte, b'T' | b'Z' | b':' | b'.' | b'-' | b'+')
        });
    if fine { value } else { "-" }
}

/// The lines of `logs` (each one file's text, oldest file first) at or after
/// `since`, reduced as described above. `since` and `now` are RFC 3339 UTC as
/// the log writes it (`2026-12-23T11:00:00`).
pub fn bundle(about: &About<'_>, logs: &[&str], since: &str, now: &str) -> String {
    bundle_within(about, logs, since, now, MAX_BYTES)
}

/// [`bundle`], with at most `max` bytes of log lines.
pub fn bundle_within(
    about: &About<'_>,
    logs: &[&str],
    since: &str,
    now: &str,
    max: usize,
) -> String {
    let mut body = Vec::new();
    for (index, text) in logs.iter().enumerate() {
        let mut keeping = false;
        let mut lines = 0;
        let start = body.len();
        for line in text.lines() {
            let line = strip_colour(line);
            match timestamp(&line) {
                Some(stamp) => {
                    keeping = stamp >= since;
                    if keeping {
                        let end = line.find(char::is_whitespace).unwrap_or(line.len());
                        let whole = &line[..end];
                        let stamp = if whole.len() <= 40
                            && whole.bytes().all(|byte| {
                                byte.is_ascii_digit()
                                    || matches!(byte, b'T' | b'Z' | b':' | b'.' | b'-' | b'+')
                            }) {
                            whole
                        } else {
                            stamp
                        };
                        if let Some(reduced) = reduce(&line, stamp) {
                            body.push(reduced);
                            lines += 1;
                        }
                    }
                }
                None => {
                    if keeping && let Some(frame) = frame(&line) {
                        body.push(format!("    {frame}"));
                    }
                }
            }
        }
        if lines > 0 {
            body.insert(start, format!("--- log {} ({lines} lines)", index + 1));
        }
    }
    // Newest lines win when the bundle is too large.
    let mut size = 0;
    let mut start = body.len();
    while start > 0 && size + body[start - 1].len() < max {
        start -= 1;
        size += body[start].len() + 1;
    }
    let mut out = format!(
        "Zuse diagnostics\napp: {} {}\nos: {}\nmade: {}\nfrom: {}\n",
        plain(about.app),
        plain(about.version),
        plain(about.os),
        time(now),
        time(since)
    );
    for workspace in about.workspaces.iter().filter(|id| word(id)) {
        out.push_str(&format!("workspace: {workspace}\n"));
    }
    for message in about.messages.iter().filter(|id| word(id)) {
        out.push_str(&format!(
            "message: {message} reference: {}\n",
            ref_of(message)
        ));
    }
    out.push_str("Only times, levels, module names, ids, codes and numbers are included. Message text, file names, links and error text are not.\n");
    if start > 0 {
        out.push_str(&format!("({start} older lines left out)\n"));
    }
    if body.is_empty() {
        out.push_str("(no log lines in this period)\n");
    }
    for line in &body[start..] {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The leading `YYYY-MM-DDTHH:MM:SS` of a log line, which sorts as text.
fn timestamp(line: &str) -> Option<&str> {
    let stamp = line.get(..19)?;
    let bytes = stamp.as_bytes();
    let digits = |range: std::ops::Range<usize>| bytes[range].iter().all(u8::is_ascii_digit);
    (digits(0..4)
        && bytes[4] == b'-'
        && digits(5..7)
        && bytes[7] == b'-'
        && digits(8..10)
        && bytes[10] == b'T'
        && digits(11..13)
        && bytes[13] == b':'
        && digits(14..16)
        && bytes[16] == b':'
        && digits(17..19))
    .then_some(stamp)
}

/// `line` without terminal colour sequences.
fn strip_colour(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains('\u{1b}') {
        return line.into();
    }
    let mut out = String::with_capacity(line.len());
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            out.push(character);
            continue;
        }
        if characters.next() == Some('[') {
            for end in characters.by_ref() {
                if end.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINCE: &str = "2026-12-23T11:00:00";

    fn about<'a>() -> About<'a> {
        About {
            app: "desktop",
            version: "0.29.4",
            os: "macOS 26.1",
            workspaces: &["workspace_1"],
            messages: &["m-1"],
        }
    }

    fn made(log: &str) -> String {
        bundle(&about(), &[log], SINCE, "2026-12-23T11:06:00Z")
    }

    #[test]
    fn ids_codes_numbers_and_the_module_are_kept_and_the_sentence_is_not() {
        let out = made(
            "2026-12-23T10:00:00.000000Z  INFO zuse: started\n\
             2026-12-23T11:05:00.000000Z  WARN zuse_engine::cloud::failure_log: cloud request refused method=POST route=\"/v1/cloud/workspaces/{id}/task-commands\" status=409 code=\"cloud_task_steer_selection_changed\" repeats=1\n",
        );
        assert!(out.contains("2026-12-23T11:05:00.000000Z WARN  zuse_engine::cloud::failure_log method=POST route=/v1/cloud/workspaces/{id}/task-commands status=409 code=cloud_task_steer_selection_changed repeats=1\n"), "{out}");
        assert!(!out.contains("cloud request refused") && !out.contains("10:00:00"));
        assert!(out.contains(&format!("message: m-1 reference: {}", ref_of("m-1"))));
        assert!(out.contains("--- log 1 (1 lines)"));
    }

    #[test]
    fn a_message_event_line_keeps_its_fixed_sentence_and_span_fields() {
        let out = made(
            "2026-12-23T11:05:00.000000Z  INFO submit{workspace=workspace_1 session=s-1}: zuse_message_trace::line: message event event=\"submit_sent\" message_id=\"m-1\" ref=MHGV8WPB attempt=1 duration_ms=12\n",
        );
        assert!(out.contains("INFO  zuse_message_trace::line message event workspace=workspace_1 session=s-1 event=submit_sent message_id=m-1 ref=MHGV8WPB attempt=1 duration_ms=12\n"), "{out}");
    }

    /// Every case the trace command's redactor is tested on, and what it
    /// must remove, must be absent here without any rule naming it.
    #[test]
    fn nothing_secret_or_personal_can_be_in_a_bundle() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(
            "../../../scripts/fixtures/trace-redaction.json"
        ))
        .unwrap();
        let removed = cases["removed"].as_array().unwrap();
        assert!(removed.len() >= 30);
        for case in removed {
            let line = case["line"].as_str().unwrap();
            for shape in [
                format!("2026-12-23T11:05:00.000000Z  WARN zuse: {line}\n"),
                format!("2026-12-23T11:05:00.000000Z  WARN zuse: failed error={line}\n"),
                format!(
                    "2026-12-23T11:05:00.000000Z  WARN zuse: failed code=x error=\"{line}\" status=500\n"
                ),
                format!(
                    "2026-12-23T11:05:00.000000Z ERROR zuse: application panic panic={line}\n{line}\n"
                ),
            ] {
                let out = made(&shape);
                for piece in case["forbidden"].as_array().unwrap() {
                    assert!(
                        !out.contains(piece.as_str().unwrap()),
                        "{}: {out}",
                        case["name"]
                    );
                }
            }
        }
    }

    #[test]
    fn a_listed_name_does_not_let_a_sentence_a_path_or_a_file_name_through() {
        let out = made(
            "2026-12-23T11:05:00.000000Z  WARN zuse: x code=\"not a code\" reason=\"the user typed this\" state=/home/sam/plan.docx kind=salary.xlsx status=abc role=a@b.co route=/Users/sam/Offer.pdf operation=https://x.example.com/a\n",
        );
        assert!(out.contains("WARN  zuse\n"), "{out}");
    }

    #[test]
    fn text_after_the_fields_or_in_an_open_quote_ends_the_line() {
        let out = made(
            "2026-12-23T11:05:00.000000Z  WARN zuse: failed status=500 error=connection refused code=typed\n\
             2026-12-23T11:05:01.000000Z  WARN zuse: failed status=501 error=\"never closed code=typed\n",
        );
        assert!(
            out.contains("status=500\n") && out.contains("status=501\n"),
            "{out}"
        );
        assert!(!out.contains("typed"));
    }

    #[test]
    fn a_panic_keeps_the_function_names_of_its_stack_only() {
        let out = made(
            "2026-12-23T11:05:01.000000Z ERROR zuse_commands::logging: application panic panic=panicked at crates/x.rs:1:1:\nthe secret words\n   3: zuse_engine::submit::send\n             at /Users/sam/zuse/crates/engine/src/submit.rs:12:5\n   4: my private note\n",
        );
        assert!(
            out.contains("ERROR zuse_commands::logging\n    3: zuse_engine::submit::send\n"),
            "{out}"
        );
        assert!(
            !out.contains("secret words")
                && !out.contains("/Users/sam")
                && !out.contains("private note")
        );
    }

    #[test]
    fn the_header_holds_only_plain_values_and_ids() {
        let about = About {
            app: "desktop",
            version: "0.29.4 https://x/?token=abc",
            os: "macOS 26.1",
            workspaces: &["workspace_1", "not an id"],
            messages: &["m-1", "see salary.xlsx"],
        };
        let out = bundle(&about, &[], SINCE, "2026-12-23T11:06:00Z");
        assert!(out.contains("app: desktop ?\n") && out.contains("workspace: workspace_1\n"));
        assert!(!out.contains("token") && !out.contains("not an id") && !out.contains("salary"));
        assert!(out.contains("(no log lines in this period)"));
    }

    #[test]
    fn the_newest_lines_win_when_it_is_too_large() {
        let mut text = String::new();
        for second in 0..9000 {
            text.push_str(&format!(
                "2026-12-23T11:{:02}:{:02}.000000Z  INFO zuse_engine::cloud: line count={second}\n",
                second / 60 % 60,
                second % 60
            ));
        }
        let out = bundle(&about(), &[&text], "2026-12-23T00:00:00", "now");
        assert!(out.len() <= MAX_BYTES + 1024);
        assert!(
            out.contains("count=8999\n")
                && !out.contains("count=0\n")
                && out.contains("older lines left out")
        );
    }

    #[test]
    fn coloured_lines_read_the_same() {
        let out = made(
            "\u{1b}[2m2026-12-23T11:05:00.000000Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m \u{1b}[2mzuse_cloud::gateway\u{1b}[0m\u{1b}[2m:\u{1b}[0m Gateway socket closed \u{1b}[3mrole\u{1b}[0m\u{1b}[2m=\u{1b}[0m\"client\" \u{1b}[3mreason\u{1b}[0m\u{1b}[2m=\u{1b}[0m\"peer_closed\"\n",
        );
        assert!(
            out.contains("WARN  zuse_cloud::gateway role=client reason=peer_closed\n"),
            "{out}"
        );
    }
}
