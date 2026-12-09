//! A live voice caption: the tail of the current utterance, its streamed words
//! veiled in exactly like transcript text, and the previous utterance fading
//! out when the speaker turn changes.
use crate::{ElemVeil, VeilSpan, slice_spans, veil_opacity};
use std::time::Instant;

/// The previous utterance fades out over this long when the turn changes.
pub const CAPTION_EXIT_MS: f32 = 180.0;

/// Text tail of `text` holding at most `max` characters, ellipsized in front.
pub fn caption_tail(text: &str, max: usize) -> String {
    caption_window(text, max).0
}

/// The shown tail, the byte offset in `text` where it starts, and the length
/// of the ellipsis in front of it.
fn caption_window(text: &str, max: usize) -> (String, usize, usize) {
    let start = text.len() - text.trim_start().len();
    let end = text.trim_end().len().max(start);
    let body = &text[start..end];
    let count = body.chars().count();
    if count <= max {
        return (body.to_owned(), start, 0);
    }
    let skip = body
        .char_indices()
        .nth(count - max)
        .map_or(body.len(), |(i, _)| i);
    let tail = &body[skip..];
    let shown = tail.trim_start();
    let ellipsis = '…'.len_utf8();
    (
        format!("…{shown}"),
        start + skip + (tail.len() - shown.len()),
        ellipsis,
    )
}

/// One frame of a caption.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptionFrame {
    pub text: String,
    /// Veiled byte ranges of `text` and their opacity (0..1).
    pub spans: Vec<VeilSpan>,
    /// The previous utterance while it fades out, and its opacity.
    pub previous: Option<(String, f32)>,
}

/// Veil state for one call's caption. Advance it with the current utterance
/// on every frame while [`is_animating`](Self::is_animating).
pub struct CaptionVeil {
    max_chars: usize,
    item: Option<String>,
    veil: ElemVeil,
    shown: String,
    outgoing: Option<(String, Instant)>,
}

impl CaptionVeil {
    pub fn new(max_chars: usize) -> Self {
        Self {
            max_chars,
            item: None,
            veil: ElemVeil::default(),
            shown: String::new(),
            outgoing: None,
        }
    }

    /// Advance to `text` of utterance `item` at `now`. A new item fades the
    /// previous caption out and the new one in from empty; a final that
    /// repeats its partials never re-animates. Reduced motion shows text
    /// directly but keeps tracking it, so turning motion back on mid-call
    /// does not re-fade what is already on screen.
    pub fn advance(
        &mut self,
        item: Option<&str>,
        text: &str,
        now: Instant,
        reduced_motion: bool,
    ) -> CaptionFrame {
        if item != self.item.as_deref() {
            let previous = std::mem::take(&mut self.shown);
            self.outgoing = (!previous.is_empty() && !reduced_motion).then_some((previous, now));
            self.item = item.map(str::to_owned);
            self.veil = ElemVeil::default();
        }
        let spans = self.veil.advance(text, now);
        let (shown, from, ellipsis) = caption_window(text, self.max_chars);
        let spans = if reduced_motion {
            Vec::new()
        } else {
            slice_spans(&spans, from, from + shown.len() - ellipsis)
                .into_iter()
                .map(|(range, alpha)| (range.start + ellipsis..range.end + ellipsis, alpha))
                .collect()
        };
        self.shown.clone_from(&shown);
        let previous = self.outgoing.take().and_then(|(previous, started)| {
            let elapsed = now.saturating_duration_since(started).as_secs_f32() * 1000.0;
            let progress = elapsed / CAPTION_EXIT_MS;
            (progress < 1.0 && !reduced_motion).then(|| {
                self.outgoing = Some((previous.clone(), started));
                (previous, 1.0 - veil_opacity(progress))
            })
        });
        CaptionFrame {
            text: shown,
            spans,
            previous,
        }
    }

    /// Something is still fading (as of the last advance): keep repainting.
    pub fn is_animating(&self) -> bool {
        self.veil.is_fading() || self.outgoing.is_some()
    }
}
