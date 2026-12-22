//! How much Slack text reaches an agent. A message reaches it whole, up to
//! Slack's own limit for one message; what is bounded is the whole context a
//! read or a request carries. When something has to be left out or cut, the
//! text the agent reads says so, so it never mistakes a cut message for the
//! author's whole message.

/// Slack's own maximum for one message's text. Nothing a person can post is
/// longer, so a message is never cut below this.
pub(super) const MESSAGE_CHARS: usize = 40_000;
/// The whole text of one channel or thread read an Intern makes.
pub(super) const READ_BYTES: usize = 120_000;
/// Earlier thread messages quoted with a request, on top of the request
/// itself (at most [`MESSAGE_CHARS`]); both fit a task command's text bound.
pub(super) const THREAD_BYTES: usize = 60_000;

/// `text` whole when it is at most `max` characters, otherwise its first
/// `max` characters followed by a line saying how much was left out.
pub(super) fn whole_or_marked(text: &str, max: usize) -> String {
    let total = text.chars().count();
    match text.char_indices().nth(max) {
        Some((end, _)) => format!(
            "{}\n\n[Zuse cut this message here: {max} of its {total} characters are shown. The rest was left out to keep this context within its size limit.]",
            &text[..end]
        ),
        None => text.to_owned(),
    }
}

/// What a message left out of a read reads as. Its id stays, so the reader
/// can still open it (with its thread).
pub(super) fn left_out(chars: usize) -> String {
    format!(
        "[Zuse left this message's text out ({chars} characters) to keep this read within its size limit. Read this message's thread to see it.]"
    )
}

/// The line that heads quoted context when its oldest lines were dropped.
pub(super) fn earlier_left_out(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "[Zuse left out 1 earlier message to keep this context within its size limit.]".into(),
        n => format!(
            "[Zuse left out {n} earlier messages to keep this context within its size limit.]"
        ),
    }
}

/// Keep the most recent of `texts` (oldest first) whole within `budget`
/// bytes in total. Returns, oldest first, `Some(text)` for each kept message
/// and `None` for each one left out. The newest message is always kept, cut
/// with a note only if it alone is larger than the budget.
pub(super) fn newest_within(texts: &[String], budget: usize) -> Vec<Option<String>> {
    let mut kept: Vec<Option<String>> = vec![None; texts.len()];
    let mut used = 0usize;
    for (index, text) in texts.iter().enumerate().rev() {
        if used + text.len() <= budget {
            used += text.len();
            kept[index] = Some(text.clone());
        } else if index == texts.len() - 1 {
            // Cut by characters to roughly the budget's worth of bytes.
            let chars = budget / 4;
            let text = whole_or_marked(text, chars.max(1));
            used += text.len();
            kept[index] = Some(text);
        } else {
            break;
        }
    }
    kept
}

/// Keep the newest of `lines` (oldest first) whole within `budget` bytes and
/// at most `max_lines`; returns how many older lines were dropped.
pub(super) fn keep_newest(lines: &mut Vec<String>, budget: usize, max_lines: usize) -> usize {
    let skip = lines.len().saturating_sub(max_lines);
    let kept = newest_within(&lines[skip..], budget);
    let dropped = skip + kept.iter().filter(|line| line.is_none()).count();
    *lines = kept.into_iter().flatten().collect();
    dropped
}

/// Lines quoted as context (oldest first), the newest kept whole within
/// `budget` bytes and at most `max_lines`. When older lines are dropped, the
/// first line says how many.
pub(super) fn quoted_lines(mut lines: Vec<String>, budget: usize, max_lines: usize) -> Vec<String> {
    let dropped = keep_newest(&mut lines, budget, max_lines);
    if dropped > 0 {
        lines.insert(0, earlier_left_out(dropped));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long spec message (2026-12-21, Legion's #crypto) reached the Intern
    /// cut at 4,000 characters with a bare "…", and it asked the author to
    /// resend. A message up to Slack's own limit arrives whole; only the
    /// overall context is bounded, and any cut says so.
    #[test]
    fn a_long_slack_message_reaches_the_agent_whole_and_any_cut_says_so() {
        let spec = "Card: ".to_owned() + &"x".repeat(12_000) + " END";
        assert_eq!(whole_or_marked(&spec, MESSAGE_CHARS), spec);
        let longest = "y".repeat(MESSAGE_CHARS);
        assert_eq!(whole_or_marked(&longest, MESSAGE_CHARS), longest);

        let cut = whole_or_marked(&"z".repeat(MESSAGE_CHARS + 10), MESSAGE_CHARS);
        assert!(cut.contains("[Zuse cut this message here: 40000 of its 40010 characters"));
        assert!(!cut.ends_with('…'));

        // A read of several messages keeps the newest whole and marks the
        // older ones it had to leave out, never cutting one silently.
        let messages = vec!["old ".repeat(20_000), spec.clone(), "latest".into()];
        let kept = newest_within(&messages, 20_000);
        assert_eq!(kept[2].as_deref(), Some("latest"));
        assert_eq!(kept[1].as_deref(), Some(spec.as_str()));
        assert_eq!(kept[0], None);
        assert!(left_out(80_000).contains("left this message's text out (80000 characters)"));

        // Quoted thread context drops the oldest lines and says how many.
        let lines: Vec<String> = (0..30)
            .map(|i| format!("line {i} {}", "w".repeat(1_000)))
            .collect();
        let quoted = quoted_lines(lines.clone(), 10_500, 20);
        assert_eq!(
            quoted[0],
            "[Zuse left out 20 earlier messages to keep this context within its size limit.]"
        );
        assert_eq!(quoted.last(), lines.last());
        assert_eq!(
            quoted_lines(lines[..3].to_vec(), 10_500, 20),
            lines[..3].to_vec()
        );

        // One reply larger than the whole budget is cut with a note, never
        // dropped with everything before it.
        let huge = vec!["h".repeat(30_000)];
        let quoted = quoted_lines(huge, 8_000, 20);
        assert_eq!(quoted.len(), 1);
        assert!(quoted[0].contains("[Zuse cut this message here: 2000 of its 30000 characters"));
    }
}
