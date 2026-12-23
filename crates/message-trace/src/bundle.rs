//! The text a person copies out of the app when something went wrong: the
//! recent part of the app's own log files with secrets and content removed,
//! under a short header. Pure: the caller reads the files and the clock, so
//! the desktop, a phone bridge and a test build the same bundle.
//!
//! The desktop keeps one file per launch and the previous one
//! (`zuse-headed.log`, `zuse-headed.log.old`); pass both, oldest first.

use crate::{redact::redact, reference::ref_of};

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

pub struct LogFile<'a> {
    pub name: &'a str,
    pub text: &'a str,
}

/// The most a bundle holds; the newest lines win.
pub const MAX_BYTES: usize = 256 * 1024;
/// Log lines longer than this are cut: nothing useful for a trace is.
const MAX_LINE: usize = 2_000;

/// Lines at or after `since` (RFC 3339 UTC, as the log writes it:
/// `2026-12-23T11:00:00`), redacted. Lines without a timestamp (a panic's
/// backtrace) follow the line above them.
pub fn bundle(about: &About<'_>, files: &[LogFile<'_>], since: &str, now: &str) -> String {
    let mut body = Vec::new();
    for file in files {
        let mut keeping = false;
        let mut kept = Vec::new();
        for line in file.text.lines() {
            if let Some(stamp) = timestamp(line) {
                keeping = stamp >= since;
            }
            if keeping && !line.trim().is_empty() {
                let line = match line.char_indices().nth(MAX_LINE) {
                    Some((end, _)) => &line[..end],
                    None => line,
                };
                kept.push(redact(line));
            }
        }
        if !kept.is_empty() {
            body.push(format!("--- {} ({} lines)", redact(file.name), kept.len()));
            body.append(&mut kept);
        }
    }
    // Newest lines win when the bundle is too large.
    let mut size = 0;
    let mut start = body.len();
    while start > 0 && size + body[start - 1].len() < MAX_BYTES {
        start -= 1;
        size += body[start].len() + 1;
    }
    let dropped = start;
    let mut out = format!(
        "Zuse diagnostics\napp: {} {}\nos: {}\nmade: {now}\nfrom: {since}\n",
        redact(about.app),
        redact(about.version),
        redact(about.os)
    );
    for workspace in about.workspaces {
        out.push_str(&format!("workspace: {}\n", redact(workspace)));
    }
    for message in about.messages {
        out.push_str(&format!(
            "message: {} reference: {}\n",
            redact(message),
            ref_of(message)
        ));
    }
    out.push_str("Secrets, message text and file names were removed on this device.\n");
    if dropped > 0 {
        out.push_str(&format!("({dropped} older lines left out)\n"));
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

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "2026-12-23T10:00:00.000000Z  INFO zuse: started\n";
    const LOG: &str = "2026-12-23T11:05:00.000000Z  WARN zuse_engine::cloud::failure_log: cloud request refused status=409 code=\"cloud_task_steer_selection_changed\"\n\
2026-12-23T11:05:01.000000Z ERROR zuse: application panic access_token=\"tok_live_value_123\"\n   3: zuse_engine::submit::send\n\
2026-12-23T11:05:02.000000Z  INFO zuse: draft kept prompt=\"my private words\" size=16\n";

    fn about<'a>() -> About<'a> {
        About {
            app: "desktop",
            version: "0.29.4",
            os: "macOS 26.1",
            workspaces: &["workspace_1"],
            messages: &["m-1"],
        }
    }

    #[test]
    fn recent_lines_only_with_the_backtrace_and_without_secrets() {
        let text = format!("{OLD}{LOG}");
        let files = [LogFile {
            name: "zuse-headed.log",
            text: &text,
        }];
        let made = bundle(
            &about(),
            &files,
            "2026-12-23T11:00:00",
            "2026-12-23T11:06:00Z",
        );
        assert!(made.contains("cloud_task_steer_selection_changed"));
        assert!(made.contains("zuse_engine::submit::send"));
        assert!(made.contains(&format!("message: m-1 reference: {}", ref_of("m-1"))));
        assert!(!made.contains("started"));
        assert!(!made.contains("tok_live_value_123"));
        assert!(!made.contains("my private words"));
        assert!(made.contains("--- zuse-headed.log (4 lines)"));
    }

    #[test]
    fn the_newest_lines_win_when_it_is_too_large() {
        let mut text = String::new();
        for second in 0..6000 {
            text.push_str(&format!(
                "2026-12-23T11:{:02}:{:02}.000000Z  INFO zuse: line number={second} {}\n",
                second / 60 % 60,
                second % 60,
                "x".repeat(80)
            ));
        }
        let made = bundle(
            &about(),
            &[LogFile {
                name: "a.log",
                text: &text,
            }],
            "2026-12-23T00:00:00",
            "now",
        );
        assert!(made.len() <= MAX_BYTES + 1024);
        assert!(made.contains("number=5999 "));
        assert!(!made.contains("number=0 "));
        assert!(made.contains("older lines left out"));
    }

    #[test]
    fn an_empty_period_says_so() {
        let made = bundle(
            &about(),
            &[LogFile {
                name: "a.log",
                text: OLD,
            }],
            "2026-12-23T11:00:00",
            "now",
        );
        assert!(made.contains("(no log lines in this period)"));
    }

    #[test]
    fn a_long_line_is_cut_on_a_character_boundary() {
        let text = format!(
            "2026-12-23T11:05:00.000000Z  INFO zuse: {}\n",
            "é ".repeat(3000)
        );
        let made = bundle(
            &about(),
            &[LogFile {
                name: "a.log",
                text: &text,
            }],
            "2026-12-23T11:00:00",
            "now",
        );
        assert!(made.lines().all(|line| line.chars().count() <= MAX_LINE));
    }
}
