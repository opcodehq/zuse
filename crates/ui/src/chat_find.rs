//! Find in chat: case-insensitive matching over the transcript's rows, and
//! the highlight state the markdown painter reads.
//!
//! The transcript is virtualized, so matching runs over the row model rather
//! than painted text. A match is "the Nth occurrence inside row R", which
//! survives streaming appends and rows scrolling in or out of view. Each
//! painted text element looks up its own occurrences when it paints.

use std::cell::{Cell, RefCell};
use std::ops::Range;

use gpui::{Bounds, Hsla, Pixels, SharedString};

use crate::markdown::parser::{Block, InlineRun};

/// Longest query searched; protects against pasting whole files.
pub const QUERY_MAX_CHARS: usize = 200;

/// The trimmed, length-capped query, lowercased for matching.
pub fn normalize_query(query: &str) -> Vec<char> {
    query
        .trim()
        .chars()
        .take(QUERY_MAX_CHARS)
        .flat_map(char::to_lowercase)
        .collect()
}

/// Non-overlapping, case-insensitive occurrences of `needle` (already
/// lowercased by [`normalize_query`]) as byte ranges of `text`. Ranges stay
/// valid in the original text even where case folding changes length.
pub fn match_ranges(text: &str, needle: &[char]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if needle.is_empty() || text.is_empty() {
        return out;
    }
    let mut start = 0;
    while start < text.len() {
        match match_at(text, start, needle) {
            Some(end) => {
                out.push(start..end);
                start = end;
            }
            None => {
                start += text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
    }
    out
}

fn match_at(text: &str, start: usize, needle: &[char]) -> Option<usize> {
    let mut matched = 0;
    for (offset, c) in text[start..].char_indices() {
        for lower in c.to_lowercase() {
            if needle.get(matched) != Some(&lower) {
                return None;
            }
            matched += 1;
        }
        if matched == needle.len() {
            return Some(start + offset + c.len_utf8());
        }
    }
    None
}

pub fn count_matches(texts: &[String], needle: &[char]) -> usize {
    texts
        .iter()
        .map(|text| match_ranges(text, needle).len())
        .sum()
}

fn runs_text(runs: &[InlineRun]) -> String {
    let mut out = String::new();
    for run in runs {
        if run.style.math {
            out.push_str(&zuse_markdown::math::format_plain(&run.text));
        } else {
            out.push_str(&run.text);
        }
    }
    out
}

/// The text elements a markdown block paints, in document order: one per
/// paragraph, heading or table cell, one per code line.
pub fn block_texts(block: &Block, out: &mut Vec<String>) {
    match block {
        Block::Paragraph { runs } | Block::Heading { runs, .. } => out.push(runs_text(runs)),
        Block::CodeBlock { code, .. } => out.extend(code.lines().map(str::to_owned)),
        Block::Math { latex } => out.push(zuse_markdown::math::format_plain(latex)),
        Block::BlockQuote { children } | Block::Callout { children, .. } => {
            for child in children {
                block_texts(child, out);
            }
        }
        Block::Details {
            summary, children, ..
        } => {
            out.push(runs_text(summary));
            for child in children {
                block_texts(child, out);
            }
        }
        Block::List { items, .. } => {
            for block in items.iter().flatten() {
                block_texts(block, out);
            }
        }
        Block::Table { header, rows, .. } => {
            for cell in header.iter().chain(rows.iter().flatten()) {
                out.push(runs_text(cell));
            }
        }
        Block::Rule => {}
    }
}

/// One occurrence: the `ordinal`-th match inside row `row_ix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindMatch {
    pub row_ix: usize,
    pub row_id: SharedString,
    pub ordinal: usize,
}

/// `index` wrapped into `0..total`.
pub fn wrap_index(index: isize, total: usize) -> Option<usize> {
    (total > 0).then(|| index.rem_euclid(total as isize) as usize)
}

/// Where a fresh query lands: the first match at or below `row_ix`, else the
/// first match overall.
pub fn first_index_from_row(row_ix: usize, matches: &[FindMatch]) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(matches.iter().position(|m| m.row_ix >= row_ix).unwrap_or(0))
}

/// Keep the active match stable while the transcript changes underneath it:
/// follow the same (row, ordinal) when it still exists, otherwise stay as
/// close as possible to the previous position.
pub fn resolve_active(
    previous: Option<&FindMatch>,
    previous_index: Option<usize>,
    matches: &[FindMatch],
) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    if let Some(previous) = previous
        && let Some(same) = matches
            .iter()
            .position(|m| m.row_id == previous.row_id && m.ordinal == previous.ordinal)
    {
        return Some(same);
    }
    Some(previous_index.map_or(0, |ix| ix.min(matches.len() - 1)))
}

/// What the painter highlights this frame.
#[derive(Clone)]
pub struct Highlight {
    /// The painted transcript surface the find bar belongs to.
    pub surface: u64,
    pub needle: Vec<char>,
    /// The active match: its row id and occurrence inside that row.
    pub active: Option<(SharedString, usize)>,
    pub wash: Hsla,
    /// The active match is filled, and its text drawn again in the color
    /// made for that fill.
    pub active_fill: Hsla,
    pub active_text: Hsla,
}

/// The active match of the text element painting now, in displayed bytes.
#[derive(Clone)]
pub struct ActiveMatch {
    pub range: Range<usize>,
    pub fill: Hsla,
    pub text: Hsla,
}

impl Highlight {
    /// Whether a painted element key (`{row}:{ix}`, `{row}:u`,
    /// `{row}-code{c}-line{l}`) belongs to `row_id`.
    pub fn key_in_row(key: &str, row_id: &str) -> bool {
        key.strip_prefix(row_id)
            .is_some_and(|rest| rest.starts_with(':') || rest.starts_with("-code"))
    }
}

thread_local! {
    static HIGHLIGHT: RefCell<Option<Highlight>> = const { RefCell::new(None) };
    static ACTIVE_MATCH: RefCell<Option<ActiveMatch>> = const { RefCell::new(None) };
    static ACTIVE_BOUNDS: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// Install (or replace) this frame's highlight for `highlight.surface`.
pub fn set_highlight(highlight: Highlight) {
    HIGHLIGHT.with(|h| *h.borrow_mut() = Some(highlight));
}

/// Drop the highlight when `surface` owns it.
pub fn clear_highlight(surface: u64) {
    HIGHLIGHT.with(|h| {
        let mut h = h.borrow_mut();
        if h.as_ref().is_some_and(|current| current.surface == surface) {
            *h = None;
        }
    });
}

/// Leave the active match for the overlay painted right after its text.
pub fn set_active_match(found: Option<ActiveMatch>) {
    ACTIVE_MATCH.with(|active| *active.borrow_mut() = found);
}

pub fn take_active_match() -> Option<ActiveMatch> {
    ACTIVE_MATCH.take()
}

/// Whether any surface is showing matches.
pub fn highlighting() -> bool {
    HIGHLIGHT.with(|h| h.borrow().is_some())
}

/// Where the painter put the active match, in window space.
pub fn note_active_bounds(bounds: Bounds<Pixels>) {
    ACTIVE_BOUNDS.set(Some(bounds));
}

/// Where the last frame put the active match; `None` when it painted none.
pub fn take_active_bounds() -> Option<Bounds<Pixels>> {
    ACTIVE_BOUNDS.take()
}

pub fn current_highlight(surface: u64) -> Option<Highlight> {
    HIGHLIGHT.with(|h| {
        h.borrow()
            .as_ref()
            .filter(|current| current.surface == surface)
            .cloned()
    })
}
