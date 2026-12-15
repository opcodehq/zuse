//! Text selection for rendered markdown (round 18).
//!
//! gpui has no built-in selection for plain text elements. Zed's markdown
//! selects continuously because its whole document is ONE element over one
//! text model; zuse renders a TREE of text elements inside a virtualized
//! list, so this module rebuilds that continuity: every frame the renderer
//! registers each painted text element in paint order (= document order),
//! and a drag anchored in one element resolves against that registry into
//! per-element SPANS — partial in the anchor/head elements, whole for every
//! element between. The wash paints per element from its span; copy joins
//! the spans in order.
//!
//! This module is the pure state half (gpui-free, unit-tested); the
//! registry, geometry and mouse listeners live in `render.rs`.

use std::ops::Range;
use std::sync::Mutex;

/// One element's slice of the selection, in document order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    /// Element key (`{row_key}:{element ix}`).
    pub key: String,
    /// Selected byte range of the element's flat text.
    pub range: Range<usize>,
    /// The element's full flat text (copy source, snapshotted at drag time
    /// so copy still works after the element scrolls out of the registry).
    pub text: String,
}

#[derive(Clone, Default)]
struct MdSelection {
    /// Painted surface (transcript) the selection lives in. Keys are only
    /// unique within one: a side chat's forked history repeats its parent's.
    surface: u64,
    held: bool,
    /// Element that owns the drag (where the mouse went down).
    anchor_key: String,
    /// Byte offset of the anchor within its element.
    anchor_ix: usize,
    dragging: bool,
    /// Document direction established while the anchor is still painted.
    /// Once virtualization moves it out of the registry, this tells us which
    /// side of the accumulated spans to preserve while extending the head.
    forward: Option<bool>,
    /// Resolved spans, document order. Empty while a click hasn't moved.
    spans: Vec<Span>,
}

#[cfg(not(test))]
fn state() -> &'static Mutex<Option<MdSelection>> {
    static STATE: std::sync::OnceLock<Mutex<Option<MdSelection>>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| Mutex::new(None))
}

/// Each test runs on its own thread: per-thread state keeps a parallel test
/// that switches tabs (and so clears the selection) from clearing another's.
#[cfg(test)]
fn state() -> &'static Mutex<Option<MdSelection>> {
    thread_local! {
        static STATE: &'static Mutex<Option<MdSelection>> =
            Box::leak(Box::new(Mutex::new(None)));
    }
    STATE.with(|state| *state)
}

/// Resolve the spans for a selection between `a` and `b`, each an
/// `(element index, byte offset)` into `elements` (document-ordered
/// `(key, text)` pairs). Handles either direction; empty slices are skipped.
pub fn resolve_spans(elements: &[(&str, &str)], a: (usize, usize), b: (usize, usize)) -> Vec<Span> {
    let (start, end) = if (a.0, a.1) <= (b.0, b.1) {
        (a, b)
    } else {
        (b, a)
    };
    let mut spans = Vec::new();
    for (ei, (key, text)) in elements.iter().enumerate().take(end.0 + 1).skip(start.0) {
        let from = if ei == start.0 { start.1 } else { 0 };
        let to = if ei == end.0 { end.1 } else { text.len() };
        let (from, to) = (from.min(text.len()), to.min(text.len()));
        // Keep empty elements strictly between the endpoints. Rendered code
        // fences register one element per source line, so a blank line must
        // contribute its newline when a selection crosses it.
        if from < to || (ei > start.0 && ei < end.0) {
            spans.push(Span {
                key: (*key).to_string(),
                range: from..to,
                text: (*text).to_string(),
            });
        }
    }
    spans
}

/// Begin a drag anchored at `(key, ix)`; claims the global selection.
pub fn begin(key: &str, ix: usize) {
    begin_in(0, key, ix);
}

/// `begin` on one of several surfaces painted in the same frame.
pub(crate) fn begin_in(surface: u64, key: &str, ix: usize) {
    *state().lock().unwrap() = Some(MdSelection {
        surface,
        held: false,
        anchor_key: key.to_string(),
        anchor_ix: ix,
        dragging: true,
        forward: None,
        spans: Vec::new(),
    });
}

/// Begin with an immediate span (double/triple click inside one element).
pub fn begin_with_span(key: &str, text: &str, range: Range<usize>) {
    begin_with_span_in(0, key, text, range);
}

/// `begin_with_span` on one of several surfaces painted in the same frame.
pub(crate) fn begin_with_span_in(surface: u64, key: &str, text: &str, range: Range<usize>) {
    *state().lock().unwrap() = Some(MdSelection {
        surface,
        held: false,
        anchor_key: key.to_string(),
        anchor_ix: range.start,
        dragging: true,
        forward: None,
        spans: vec![Span {
            key: key.to_string(),
            range,
            text: text.to_string(),
        }],
    });
}

/// The live drag's anchor, if `key` owns it: `(anchor byte offset)`.
pub fn drag_anchor(key: &str) -> Option<usize> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref()?;
    (sel.dragging && sel.anchor_key == key).then_some(sel.anchor_ix)
}

pub(crate) fn anchor_key() -> Option<String> {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| s.anchor_key.clone())
}

/// The surface the selection lives in (0 when there is none).
pub(crate) fn anchor_surface() -> u64 {
    state().lock().unwrap().as_ref().map_or(0, |s| s.surface)
}

/// Whether a markdown selection drag is currently in flight.
pub fn is_dragging() -> bool {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|selection| selection.dragging)
}

/// Resolve a drag head against this frame's visible elements.
///
/// While the anchor is visible this is a normal replacement, which lets the
/// user contract or reverse the selection. Once a virtualized list scrolls the
/// anchor away, merge through an overlapping selected element instead. The
/// overlap preserves text that is no longer painted while allowing newly
/// visible elements at the drag edge to join the selection.
pub fn update_drag(elements: &[(&str, &str)], head: (usize, usize)) -> bool {
    let mut guard = state().lock().unwrap();
    let Some(selection) = guard.as_mut().filter(|selection| selection.dragging) else {
        return false;
    };
    let spans = if let Some(anchor_ei) = elements
        .iter()
        .position(|(key, _)| *key == selection.anchor_key)
    {
        let anchor = (anchor_ei, selection.anchor_ix);
        selection.forward = Some(anchor <= head);
        resolve_spans(elements, anchor, head)
    } else {
        let Some(forward) = selection.forward else {
            return false;
        };
        let Some(spans) = extend_virtualized_drag(&selection.spans, elements, head, forward) else {
            return false;
        };
        spans
    };
    if selection.spans == spans {
        return false;
    }
    selection.spans = spans;
    true
}

fn extend_virtualized_drag(
    existing: &[Span],
    elements: &[(&str, &str)],
    head: (usize, usize),
    forward: bool,
) -> Option<Vec<Span>> {
    if forward {
        let (element_ix, span_ix) =
            elements
                .iter()
                .enumerate()
                .find_map(|(element_ix, (key, _))| {
                    existing
                        .iter()
                        .position(|span| span.key == *key)
                        .map(|span_ix| (element_ix, span_ix))
                })?;
        let start = existing[span_ix].range.start;
        let mut merged = existing[..span_ix].to_vec();
        merged.extend(resolve_spans(elements, (element_ix, start), head));
        Some(merged)
    } else {
        let (element_ix, span_ix) =
            elements
                .iter()
                .enumerate()
                .rev()
                .find_map(|(element_ix, (key, _))| {
                    existing
                        .iter()
                        .position(|span| span.key == *key)
                        .map(|span_ix| (element_ix, span_ix))
                })?;
        let end = existing[span_ix].range.end;
        let mut merged = resolve_spans(elements, head, (element_ix, end));
        merged.extend_from_slice(&existing[span_ix + 1..]);
        Some(merged)
    }
}

/// Replace the resolved spans (drag update). Returns true if they changed.
pub fn update_spans(spans: Vec<Span>) -> bool {
    let mut guard = state().lock().unwrap();
    let Some(sel) = guard.as_mut() else {
        return false;
    };
    if sel.spans == spans {
        return false;
    }
    sel.spans = spans;
    true
}

/// End the drag for `key`'s claim; returns the joined text if non-empty.
pub fn end_drag(key: &str) -> Option<String> {
    let mut guard = state().lock().unwrap();
    let sel = guard.as_mut()?;
    if sel.anchor_key != key || !sel.dragging {
        return None;
    }
    sel.dragging = false;
    if sel.spans.iter().all(|s| s.range.is_empty()) {
        *guard = None;
        return None;
    }
    Some(join_spans(&sel.spans))
}

/// End whichever drag is active, even when virtualization has removed the
/// anchor element (and therefore its frame-scoped mouse-up listener).
pub fn end_active_drag() -> Option<String> {
    let mut guard = state().lock().unwrap();
    let sel = guard.as_mut()?;
    if !sel.dragging {
        return None;
    }
    sel.dragging = false;
    if sel.spans.iter().all(|span| span.range.is_empty()) {
        *guard = None;
        return None;
    }
    Some(join_spans(&sel.spans))
}

/// Clear if `key` owns a settled selection (a mouse-down landed outside the
/// owner; the element the down landed IN claims right after). True if cleared.
pub fn clear_if_owner(key: &str) -> bool {
    let mut guard = state().lock().unwrap();
    if guard
        .as_ref()
        .is_some_and(|s| s.anchor_key == key && !s.dragging && !s.held)
    {
        *guard = None;
        return true;
    }
    false
}

/// Clear whichever settled selection exists: a press was consumed by chrome
/// floating over the text, so no text element sees it. True if cleared.
pub(crate) fn clear_settled() -> bool {
    state()
        .lock()
        .unwrap()
        .take_if(|s| !s.dragging && !s.held)
        .is_some()
}

/// The wash range for `key` painted on `surface` this frame (empty ⇒ nothing
/// to paint). Another surface showing the same key stays unwashed.
pub fn wash_range(surface: u64, key: &str) -> Option<Range<usize>> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref().filter(|sel| sel.surface == surface)?;
    sel.spans
        .iter()
        .find(|s| s.key == key && !s.range.is_empty())
        .map(|s| s.range.clone())
}

/// Preserve a highlighted passage while its annotation input takes focus.
pub(crate) fn hold(surface: u64, held: bool) {
    if let Some(selection) = state()
        .lock()
        .unwrap()
        .as_mut()
        .filter(|s| s.surface == surface)
    {
        selection.held = held;
    }
}

pub(crate) fn clear_surface(surface: u64) {
    let mut selection = state().lock().unwrap();
    if selection.as_ref().is_some_and(|s| s.surface == surface) {
        *selection = None;
    }
}

pub(crate) fn selected_spans(surface: u64) -> Vec<Span> {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .filter(|s| s.surface == surface)
        .map(|s| s.spans.clone())
        .unwrap_or_default()
}

/// The full selected text (Cmd+C), spans joined in document order.
pub fn selected_text() -> Option<String> {
    let guard = state().lock().unwrap();
    let sel = guard.as_ref()?;
    if sel.spans.iter().all(|s| s.range.is_empty()) {
        return None;
    }
    Some(join_spans(&sel.spans))
}

fn join_spans(spans: &[Span]) -> String {
    spans
        .iter()
        .map(|s| &s.text[s.range.clone()])
        .collect::<Vec<_>>()
        .join("\n")
}

/// Word range around `ix` for double-click selection: an alphanumeric/`_`
/// run, or the single non-space char under the cursor, or empty at spaces.
pub fn word_range(text: &str, ix: usize) -> Range<usize> {
    let mut ix = ix.min(text.len());
    // Snap into a char boundary (mouse indices should already be on one;
    // defensive against mid-char byte offsets).
    while ix > 0 && !text.is_char_boundary(ix) {
        ix -= 1;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let before = text[..ix].chars().next_back();
    let at = text[ix..].chars().next();
    // Off a word boundary entirely: select the single char (or nothing).
    if !at.is_some_and(is_word) && !before.is_some_and(is_word) {
        return match at {
            Some(c) if !c.is_whitespace() => ix..ix + c.len_utf8(),
            _ => ix..ix,
        };
    }
    let start = text[..ix]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map(|(i, _)| i)
        .unwrap_or(ix);
    let end = text[ix..]
        .char_indices()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map(|(i, c)| ix + i + c.len_utf8())
        .unwrap_or(ix);
    start..end
}
