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

/// Whether `copy` has `part` as it is or further along: text only grows, and
/// an answered question or a finished tool stays so.
fn carries(copy: &MessagePart, part: &MessagePart) -> bool {
    use MessagePart::{Input, Reasoning, Text, Tool};
    copy.id() == part.id()
        && match (copy, part) {
            (Text { text: copy, .. }, Text { text, .. })
            | (Reasoning { text: copy, .. }, Reasoning { text, .. }) => {
                copy.starts_with(text.as_str())
            }
            (Tool { resolved, .. }, Tool { resolved: true, .. })
            | (Input { resolved, .. }, Input { resolved: true, .. }) => *resolved,
            _ => true,
        }
}

/// One turn of a copy, its segments joined.
struct Turn<'a> {
    root: &'a str,
    parts: Vec<&'a MessagePart>,
    streaming: bool,
    /// The copy starts inside this turn: earlier parts of it are not there.
    cut: bool,
}

fn turns(rows: &[SessionMessageEntry]) -> Vec<Turn<'_>> {
    let mut turns: Vec<Turn<'_>> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    for row in rows {
        let root = root(row);
        let at = *known.entry(root).or_insert_with(|| {
            turns.push(Turn {
                root,
                parts: Vec::new(),
                streaming: row.status == Some(MessageStatus::Streaming),
                cut: row.continuation_of.is_some(),
            });
            turns.len() - 1
        });
        turns[at].parts.extend(&row.parts);
    }
    turns
}

/// Whether `other` has something `copy` lacks: a message, a part, the rest
/// of a text, or the end of a turn.
fn lacks(copy: &[Turn], other: &[Turn]) -> bool {
    let known: HashMap<&str, &Turn> = copy.iter().map(|turn| (turn.root, turn)).collect();
    other.iter().any(|turn| {
        let Some(own) = known.get(turn.root) else {
            return true;
        };
        if own.streaming && !turn.streaming {
            return true;
        }
        // Every segment names its parts from the start again ("t0", "r1"),
        // so each part is looked for before the one found last, from the
        // end: that is where a copy that starts inside the turn has it all.
        let mut left = own.parts.as_slice();
        turn.parts.iter().rev().any(
            |part| match left.iter().rposition(|own| carries(own, part)) {
                Some(found) => {
                    left = &left[..found];
                    false
                }
                None => !(own.cut && left.is_empty()),
            },
        )
    })
}

/// Whether `saved`, a copy of the same conversation, is from before `shown`:
/// it lacks something shown and has nothing that is not shown. A computer
/// only ever adds to a conversation, so that is what an earlier copy looks
/// like. Copies that differ in any other way are not older: the server's
/// wins, and nothing it has that is new is ever held back.
///
/// `saved` may be a page of the latest messages, and so may `shown`: what
/// one has from before the other's start says nothing.
pub fn precedes_shown(saved: &[SessionMessageEntry], shown: &[SessionMessageEntry]) -> bool {
    // Nothing saved yet, or a page whose newest message was too big for it.
    if saved.is_empty() {
        return !shown.is_empty();
    }
    let (saved, shown) = (turns(saved), turns(shown));
    let start = |of: &[Turn], page: &[Turn]| {
        let first = page.first()?.root;
        of.iter().position(|turn| turn.root == first)
    };
    let (saved, shown) = if let Some(from) = start(&shown, &saved) {
        (&saved[..], &shown[from..])
    } else if let Some(from) = start(&saved, &shown) {
        (&saved[from..], &shown[..])
    } else {
        // Nothing in common: the conversation went on past what is shown.
        return false;
    };
    lacks(saved, shown) && !lacks(shown, saved)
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
    }

    /// Being shown an old copy for a moment is a blink; holding back a new
    /// one hides messages for as long as the computer is away. So a copy
    /// that adds anything is never older, whatever else differs.
    #[test]
    fn a_copy_with_anything_new_is_never_older() {
        let shown = [row("a", "one", "complete"), row("b", "two", "complete")];
        let next = row("c", "three", "complete");
        let whatever_differs = [
            vec![shown[0].clone(), row("b", "***", "complete"), next.clone()],
            vec![shown[0].clone(), row("b", "t", "complete"), next.clone()],
            vec![shown[0].clone(), row("b", "two", "streaming"), next.clone()],
            vec![shown[0].clone(), next.clone()],
            vec![shown[1].clone(), next.clone()],
            vec![next],
        ];
        for saved in &whatever_differs {
            assert!(!precedes_shown(saved, &shown), "{saved:?}");
        }
        // Each has something the other lacks: the server's copy wins.
        let masked = [shown[0].clone(), row("b", "***", "complete")];
        assert!(!precedes_shown(&masked, &shown), "another text");
        let other = [shown[0].clone(), row("x", "x", "complete")];
        assert!(!precedes_shown(&other, &shown), "another message");
        let mut longer = [shown[0].clone(), row("b", "tw", "complete")];
        longer[1].parts.extend(row("z", "more", "complete").parts);
        assert!(!precedes_shown(&longer, &shown), "another part");
        // The page goes further back than the screen: that is not new.
        let back = [row("0", "zero", "complete"), shown[0].clone()];
        assert!(precedes_shown(&back, &shown));
    }

    /// Each segment of a turn names its parts from the start again: the
    /// screen has two parts called "t0" in one message.
    #[test]
    fn segments_that_name_their_parts_alike_are_told_apart() {
        let segment = |root: Option<&str>, id: &str, text: &str| {
            let mut row = row(id, text, "complete");
            row.continuation_of = root.map(str::to_owned);
            row.parts = serde_json::from_value(json!([
                {"id":"t0","kind":"text","text":text}]))
            .unwrap();
            row
        };
        let segments = [
            segment(None, "a", "Looking."),
            segment(Some("a"), "a2", "Found it."),
            segment(Some("a"), "a3", "Found it."),
        ];
        let mut joined = segments[0].clone();
        joined.parts.extend(segments[1].parts.clone());
        joined.parts.extend(segments[2].parts.clone());
        let shown = [joined];
        assert!(!precedes_shown(&segments, &shown), "the same");
        assert!(precedes_shown(&segments[..1], &shown), "the first only");
        assert!(precedes_shown(&segments[..2], &shown), "without the last");
        assert!(!precedes_shown(&segments[1..], &shown), "from inside it");
        assert!(!precedes_shown(&segments[2..], &shown), "its last alone");
        let mut begun = segments.clone();
        begun[2] = segment(Some("a"), "a3", "Fou");
        assert!(precedes_shown(&begun, &shown), "its last only begun");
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
