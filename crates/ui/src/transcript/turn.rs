//! Everything the agent did for one message is one turn, though a usage
//! limit, a background task or a restart can split it over several entries.
//! It closes once: one footer, with the time of all of them.
use super::*;

/// Marks a row that carries a footer, which changes its height.
const FOOTER: u64 = 1 << 62;

/// What a settled entry's last row says under it.
pub(super) struct Footer {
    timestamp: i64,
    reply: Option<SharedString>,
}

/// Take the footer off an entry's rows. An entry that still streams has none.
pub(super) fn take_footer(rows: &mut [Row]) -> Option<Footer> {
    let last = rows.last_mut()?;
    let timestamp = last.timestamp.take()?;
    last.version ^= FOOTER;
    Some(Footer {
        timestamp,
        reply: last.copy_text.take(),
    })
}

/// The turn being laid out, one entry after another.
#[derive(Default)]
pub(super) struct Turn {
    worked_ms: i64,
    replies: Vec<SharedString>,
    /// The row that closes the turn so far.
    footer_at: Option<usize>,
}

impl Turn {
    /// Lay out the turn's next entry after `rows`: the footer moves down to
    /// its last row, or waits while it streams.
    pub(super) fn push(
        &mut self,
        rows: &mut Vec<Row>,
        entry: Vec<Row>,
        footer: Option<Footer>,
        worked_ms: i64,
    ) {
        if entry.is_empty() {
            return;
        }
        if let Some(at) = self.footer_at.take() {
            take_footer(&mut rows[..=at]);
        }
        rows.extend(entry);
        self.worked_ms += worked_ms;
        let Some(footer) = footer else { return };
        self.replies.extend(footer.reply);
        let at = rows.len() - 1;
        let last = &mut rows[at];
        last.version ^= FOOTER;
        last.timestamp = Some(footer.timestamp);
        last.copy_text = match self.replies.as_slice() {
            [] => None,
            [reply] => Some(reply.clone()),
            replies => Some(replies.join("\n\n").into()),
        };
        self.footer_at = Some(at);
    }

    pub(super) fn worked_secs(&self) -> Option<i64> {
        (self.worked_ms > 0).then(|| (self.worked_ms / 1000).max(1))
    }
}

#[cfg(test)]
mod tests {
    use super::super::row_model::{RowModel, RowSource};
    use super::super::tests::{assistant, text_part, tool_part};
    use super::*;

    fn ask(id: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            role: MessageRole::User,
            ..assistant(id, MessageStatus::Complete, vec![text_part("p", "Go on")])
        }
    }

    fn worked(id: &str, minutes: i64, parts: Vec<MessagePart>) -> SessionMessageEntry {
        SessionMessageEntry {
            duration_ms: Some(minutes * 60_000),
            ..assistant(id, MessageStatus::Complete, parts)
        }
    }

    fn answered(id: &str, minutes: i64, reply: &str) -> SessionMessageEntry {
        let parts = vec![
            text_part("note", "Looking."),
            tool_part("t", "ls"),
            text_part("reply", reply),
        ];
        worked(id, minutes, parts)
    }

    /// Each footer: the row it is under, the time it shows and what it copies.
    fn footers(entries: &[SessionMessageEntry]) -> Vec<(String, Option<i64>, String)> {
        let mut model = RowModel::default();
        model.update(RowSource {
            entries,
            unrun: &[],
            echoes: &[],
            prepared: None,
            baseline: None,
            compact: false,
            coordinator: false,
            open_question_in_composer: false,
            answer_in_flight: None,
            authoritative_empty: false,
            last_elapsed: &HashMap::new(),
            fold_open: &|_| false,
            now: Instant::now(),
        });
        let footed = model.rows().iter().filter(|row| row.timestamp.is_some());
        footed
            .map(|row| {
                (
                    row.id.to_string(),
                    model.worked_secs(&row.entry_id).map(|secs| secs / 60),
                    row.copy_text.clone().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    fn footer(row: &str, minutes: Option<i64>, copies: &str) -> (String, Option<i64>, String) {
        (row.into(), minutes, copies.into())
    }

    #[test]
    fn a_turn_split_by_a_limit_closes_once_with_its_whole_time() {
        let mut entries = vec![
            ask("u1"),
            answered("a", 134, "First."),
            answered("b", 60, "Second."),
            ask("u2"),
            answered("c", 2, "Third."),
        ];
        assert_eq!(
            footers(&entries),
            [
                footer("u1", None, "Go on"),
                footer("b#reply.0", Some(194), "First.\n\nSecond."),
                footer("u2", None, "Go on"),
                footer("c#reply.0", Some(2), "Third."),
            ]
        );
        // An entry that shows nothing leaves the footer where it was.
        entries.push(worked("d", 0, Vec::new()));
        assert_eq!(footers(&entries).len(), 4);
        // Picked up again: the turn isn't over.
        let live = vec![text_part("p", "Still going")];
        entries.push(assistant("e", MessageStatus::Streaming, live));
        assert_eq!(footers(&entries).len(), 3);
    }

    #[test]
    fn a_turn_that_ends_on_work_closes_under_its_fold() {
        let entries = [
            answered("a", 5, "First."),
            worked("b", 1, vec![tool_part("t", "ls")]),
        ];
        assert_eq!(footers(&entries), [footer("b#work", Some(6), "First.")]);
    }
}
