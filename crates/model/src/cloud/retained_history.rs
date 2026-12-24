//! Keep verified, contiguous older ranges when a bounded latest page is refreshed,
//! and tell a saved copy from before what is on screen.
use crate::{
    MessagePart, MessageStatus, SessionMessageEntry, TranscriptBaseline, TranscriptFrame,
    cloud::Head,
};
use std::collections::HashMap;

/// The entry `row` belongs to: a live transcript joins a turn's later
/// segments onto its first, a saved copy lists them one by one.
fn root(row: &SessionMessageEntry) -> &str {
    row.continuation_of.as_deref().unwrap_or(&row.id)
}

/// Whether `saved` has `shown` as it is or further along: text only grows,
/// and an answered question or a finished tool stays so.
fn carries(saved: &MessagePart, shown: &MessagePart) -> bool {
    use MessagePart::{Input, Reasoning, Text, Tool};
    match (saved, shown) {
        (Text { text: saved, .. }, Text { text: shown, .. })
        | (Reasoning { text: saved, .. }, Reasoning { text: shown, .. }) => {
            saved.starts_with(shown.as_str())
        }
        (Tool { resolved, .. }, Tool { resolved: true, .. })
        | (Input { resolved, .. }, Input { resolved: true, .. }) => *resolved,
        _ => true,
    }
}

/// Whether `saved`, a copy of the same conversation, is from before `shown`.
/// A computer only ever adds to a conversation: messages, parts, text at a
/// part's end. So a later copy holds everything an earlier one does, by id,
/// and one that lacks something shown is older. `saved` may be a page of the
/// latest messages: what `shown` has before the page's start says nothing.
pub fn precedes_shown(saved: &[SessionMessageEntry], shown: &[SessionMessageEntry]) -> bool {
    let Some(first) = saved.first() else {
        return !shown.is_empty();
    };
    let mut held: HashMap<&str, (&SessionMessageEntry, HashMap<&str, &MessagePart>)> =
        HashMap::new();
    for row in saved {
        let (_, parts) = held.entry(root(row)).or_insert((row, HashMap::new()));
        parts.extend(row.parts.iter().map(|part| (part.id(), part)));
    }
    let from = match shown.iter().position(|row| root(row) == root(first)) {
        Some(from) => from,
        // The page starts before everything shown.
        None if shown
            .first()
            .is_some_and(|row| held.contains_key(root(row))) =>
        {
            0
        }
        // Nothing in common: the conversation went on past what is shown.
        None => return false,
    };
    // A page can start in the middle of a turn: that turn's earlier parts
    // are on the page before.
    let mid_turn = first.continuation_of.is_some();
    shown[from..].iter().enumerate().any(|(index, row)| {
        let Some((saved, parts)) = held.get(root(row)) else {
            return true;
        };
        let streaming = |row: &SessionMessageEntry| row.status == Some(MessageStatus::Streaming);
        if streaming(saved) && !streaming(row) {
            return true;
        }
        let skip = if index == 0 && mid_turn {
            row.parts
                .iter()
                .position(|part| parts.contains_key(part.id()))
                .unwrap_or(row.parts.len())
        } else {
            0
        };
        row.parts[skip..].iter().any(|part| {
            parts
                .get(part.id())
                .is_none_or(|saved| !carries(saved, part))
        })
    })
}

pub fn merge_loaded_prefix(prior: &Head, next: &mut Head) -> bool {
    if prior.workspace_id != next.workspace_id
        || prior.session_id != next.session_id
        || prior.runtime_generation != next.runtime_generation
        || prior.schema_version != next.schema_version
        || prior.payload_format != next.payload_format
        || prior.cursor.epoch.is_empty()
        || prior.cursor.epoch != next.cursor.epoch
        || next.cursor.version < prior.cursor.version
    {
        return false;
    }
    let (TranscriptFrame::Reset { reset: old }, TranscriptFrame::Reset { reset: incoming }) =
        (&prior.transcript.frame, &next.transcript.frame)
    else {
        return false;
    };
    let Some(first) = incoming.first() else {
        return false;
    };
    let Some(prefix) = old.iter().position(|entry| entry.id == first.id) else {
        return false;
    };
    let before = prior.older_message_sequence.unwrap_or(0);
    if before < 0
        || before.checked_add(prefix as i64) != Some(next.older_message_sequence.unwrap_or(0))
        || incoming.len() < old.len() - prefix
        || !old[prefix..]
            .iter()
            .zip(incoming.iter())
            .all(|(old, new)| old.id == new.id)
    {
        return false;
    }
    let mut ids = std::collections::HashSet::new();
    if !old[..prefix]
        .iter()
        .chain(incoming.iter())
        .all(|entry| ids.insert(&entry.id))
    {
        return false;
    }
    if prefix > 0 {
        let mut entries = old[..prefix].to_vec();
        entries.extend(incoming.iter().cloned());
        next.transcript.replay_baseline = Some(TranscriptBaseline::capture(&entries));
        next.transcript.frame = TranscriptFrame::Reset {
            reset: entries.into(),
        };
        next.older_message_sequence = prior.older_message_sequence;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(id: &str, text: &str, status: &str) -> SessionMessageEntry {
        serde_json::from_value(json!({"id":id,"role":"assistant","createdAt":1,
            "deviceId":"d","status":status,
            "parts":[{"id":format!("text:{id}"),"kind":"text","text":text}]}))
        .unwrap()
    }
    fn part_of(root: &str, id: &str, text: &str) -> SessionMessageEntry {
        SessionMessageEntry {
            continuation_of: Some(root.into()),
            ..row(id, text, "complete")
        }
    }
    fn question(answered: bool) -> SessionMessageEntry {
        serde_json::from_value(json!({"id":"q","role":"assistant","createdAt":1,
            "deviceId":"d","status":"complete","parts":[{"id":"ask","kind":"input",
            "requestId":"ask","questions":[],"resolved":answered}]}))
        .unwrap()
    }

    /// The order comes from what the copies hold, by id: never from how
    /// many messages there are or when they were read.
    #[test]
    fn a_copy_that_lacks_something_shown_is_from_before_it() {
        let shown = [row("a", "one", "complete"), row("b", "two", "complete")];
        assert!(!precedes_shown(&shown, &shown), "the same");
        assert!(precedes_shown(&[], &shown), "nothing saved yet");
        assert!(precedes_shown(&shown[..1], &shown), "lacks the answer");
        let begun = [shown[0].clone(), row("b", "tw", "streaming")];
        assert!(precedes_shown(&begun, &shown), "only its start");
        assert!(!precedes_shown(&shown, &begun), "finished since");
        let unsettled = [shown[0].clone(), row("b", "two", "streaming")];
        assert!(precedes_shown(&unsettled, &shown), "still running then");
        assert!(precedes_shown(&[question(false)], &[question(true)]));
        assert!(!precedes_shown(&[question(true)], &[question(false)]));
        // More messages, and still without the one shown.
        let other = [row("x", "x", "complete"), shown[0].clone()];
        assert!(precedes_shown(&other, &shown));
    }

    /// A saved page holds the latest messages only, and lists a turn's
    /// segments one by one where the screen has them joined.
    #[test]
    fn a_later_page_is_newer_however_much_it_leaves_out() {
        let mut turn = row("b", "two", "complete");
        turn.parts.extend(part_of("b", "b2", "more").parts);
        let shown = [row("a", "one", "complete"), turn];
        let segments = [
            row("b", "two", "complete"),
            part_of("b", "b2", "more"),
            row("c", "three", "complete"),
        ];
        assert!(!precedes_shown(&segments, &shown), "from the turn's start");
        assert!(!precedes_shown(&segments[1..], &shown), "from inside it");
        assert!(precedes_shown(&segments[..1], &shown), "lacks a segment");
        assert!(!precedes_shown(&segments[2..], &shown), "went on past it");
        // The screen may hold fewer earlier messages than the page.
        assert!(!precedes_shown(&segments, &shown[1..]));
        let page = [shown[0].clone(), segments[0].clone()];
        assert!(precedes_shown(&page, &shown[1..]));
    }
}
