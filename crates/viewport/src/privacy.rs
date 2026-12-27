//! Hides sensitive text while the screen is shared or recorded.
//!
//! One value for the whole app says whether it is hidden. It decides what is
//! painted and nothing else: layout, selection, copying and saving keep to
//! the real text, and turning it on or off only repaints.
//!
//! [`SensitiveText`] draws any text that may hold something sensitive. Views
//! that paint text themselves ask [`is_hidden`] and paint [`cover`]s.

use crate::{palette, text_paint};
use gpui::{prelude::*, *};
use gpui_base::input::{InputBaseState, InputModeKind, RopeExt as _};
use std::{cell::RefCell, ops::Range, rc::Rc};
pub use zuse_sensitive::{Lines, Match, find};

#[derive(Default)]
struct Hidden(bool);
impl Global for Hidden {}

/// Whether sensitive text is hidden on this screen.
pub fn is_hidden(cx: &App) -> bool {
    cx.try_global::<Hidden>().is_some_and(|hidden| hidden.0)
}

pub fn set_hidden(hidden: bool, cx: &mut App) {
    cx.set_global(Hidden(hidden));
    cx.refresh_windows();
}

/// Where the parts that were found are.
pub fn ranges(found: Vec<Match>) -> Vec<Range<usize>> {
    found.into_iter().map(|part| part.range).collect()
}

/// What is hidden now of a text, for a view that paints it itself.
pub fn hidden_in(text: &str, cx: &App) -> Vec<Range<usize>> {
    if is_hidden(cx) {
        ranges(find(text))
    } else {
        Vec::new()
    }
}

/// `text` with dots in place of what is hidden now, for a system banner and
/// other places that take plain text only.
pub fn with_dots(text: &str, cx: &App) -> String {
    let mut shown = String::new();
    let mut rest = 0;
    for part in hidden_in(text, cx) {
        shown.push_str(&text[rest..part.start]);
        shown.push_str("•••");
        rest = part.end;
    }
    shown + &text[rest..]
}

/// What is hidden now of each row, where longer lines were cut into rows of
/// `cols` characters. So a full row goes on in the next, after its indent.
pub fn hidden_in_rows(rows: &[&str], cols: usize, cx: &App) -> Vec<Vec<Range<usize>>> {
    if !is_hidden(cx) {
        return vec![Vec::new(); rows.len()];
    }
    let mut lines = Lines::default();
    let mut hidden = Vec::new();
    for rows in rows.chunk_by(|row, _| row.chars().count() == cols) {
        let texts: Vec<_> = rows.iter().map(|row| row.trim_start()).collect();
        for (row, found) in rows.iter().zip(lines.read_rows(&texts)) {
            let indent = row.len() - row.trim_start().len();
            let parts = ranges(found).into_iter();
            hidden.push(
                parts
                    .map(|part| part.start + indent..part.end + indent)
                    .collect(),
            );
        }
    }
    hidden
}

/// `runs` with the hidden parts left blank. The glyphs keep their places, but
/// none reaches out from under its block.
pub fn clear(runs: Vec<TextRun>, hidden: &[Range<usize>]) -> Vec<TextRun> {
    let blank: Vec<_> = hidden.iter().map(|part| (part.clone(), 0.)).collect();
    text_paint::with_opacity(runs, &blank)
}

/// GPUI's [`StyledText`], with blocks over its sensitive parts while they
/// are hidden.
pub struct SensitiveText {
    text: SharedString,
    styled: StyledText,
    styling: Styling,
    parts: Parts,
    hidden: HiddenParts,
}

enum Styling {
    Runs(Vec<TextRun>),
    /// On top of the style the text inherits.
    Highlights(Vec<(Range<usize>, HighlightStyle)>),
}

enum Parts {
    /// Looked for in the text, which goes on where these lines ended.
    Below(Lines),
    Named(Vec<Range<usize>>),
}

/// What a [`SensitiveText`] hides in this frame, known once it is laid out.
/// For overlays that draw parts of the text again.
#[derive(Clone, Default)]
pub struct HiddenParts(Rc<RefCell<Vec<Range<usize>>>>);

impl HiddenParts {
    pub fn overlap(&self, range: &Range<usize>) -> bool {
        let parts = self.0.borrow();
        parts
            .iter()
            .any(|part| part.start < range.end && range.start < part.end)
    }
}

impl SensitiveText {
    pub fn new(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self {
            styled: StyledText::new(text.clone()),
            text,
            styling: Styling::Highlights(Vec::new()),
            parts: Parts::Below(Lines::default()),
            hidden: HiddenParts::default(),
        }
    }

    /// A value known to be sensitive, whatever it looks like.
    pub fn value(text: impl Into<SharedString>) -> Self {
        let text = Self::new(text);
        let all = 0..text.text.len();
        text.hiding(vec![all])
    }

    pub fn with_runs(mut self, runs: Vec<TextRun>) -> Self {
        self.styling = Styling::Runs(runs);
        self
    }

    pub fn with_highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        self.styling = Styling::Highlights(highlights.into_iter().collect());
        self
    }

    /// See [`StyledText::with_font_family_overrides`].
    pub fn with_font_family_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>,
    ) -> Self {
        self.styled = self.styled.with_font_family_overrides(overrides);
        self
    }

    /// The lines above, for one line of a longer text: only they tell that
    /// it belongs to a private key.
    pub fn below(mut self, above: Lines) -> Self {
        self.parts = Parts::Below(above);
        self
    }

    /// The sensitive parts, where they are known already or this text shows
    /// a longer one shortened, so that looking at it alone would miss some.
    pub fn hiding(mut self, parts: Vec<Range<usize>>) -> Self {
        self.parts = Parts::Named(parts);
        self
    }

    pub fn text(&self) -> &SharedString {
        &self.text
    }

    /// See [`StyledText::layout`].
    pub fn layout(&self) -> &TextLayout {
        self.styled.layout()
    }

    pub fn hidden(&self) -> &HiddenParts {
        &self.hidden
    }
}

impl IntoElement for SensitiveText {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for SensitiveText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let hidden = match &mut self.parts {
            _ if !is_hidden(cx) => Vec::new(),
            Parts::Below(lines) => ranges(lines.read(&self.text)),
            Parts::Named(parts) => std::mem::take(parts),
        };
        let styled = std::mem::replace(&mut self.styled, StyledText::new(""));
        let styling = std::mem::replace(&mut self.styling, Styling::Highlights(Vec::new()));
        self.styled = match styling {
            Styling::Runs(runs) => styled.with_runs(clear(runs, &hidden)),
            Styling::Highlights(highlights) => {
                let blank = HighlightStyle {
                    fade_out: Some(1.),
                    ..Default::default()
                };
                let blank = hidden.iter().map(|part| (part.clone(), blank));
                styled.with_highlights(combine_highlights(highlights, blank))
            }
        };
        self.hidden.0.replace(hidden);
        self.styled.request_layout(None, None, window, cx)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.styled
            .prepaint(None, None, bounds, &mut (), window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.styled
            .paint(None, None, bounds, &mut (), &mut (), window, cx);
        let hidden = self.hidden.0.borrow();
        if hidden.is_empty() {
            return;
        }
        let layout = self.styled.layout().clone();
        let shown = layout.text();
        for part in hidden.iter() {
            let part = range_in_shortened(&self.text, &shown, part);
            text_paint::each_row(window, &layout, &part, |window, row| {
                cover(window, row.bounds, row.text.font_size);
            });
        }
    }
}

/// Where `range` of `text` is in `shown`, the same text with a middle or an
/// end replaced by an ellipsis to fit its box.
fn range_in_shortened(text: &str, shown: &str, range: &Range<usize>) -> Range<usize> {
    let same = |a: &str, b: &str| -> usize {
        let pairs = a.chars().zip(b.chars());
        let same = pairs.take_while(|(a, b)| a == b);
        same.map(|(c, _)| c.len_utf8()).sum()
    };
    if text == shown {
        return range.clone();
    }
    let start = same(text, shown);
    let rest = &shown[start..];
    let end: usize = text[start..]
        .chars()
        .rev()
        .zip(rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    // What was cut out lies behind the ellipsis.
    let (cut, ellipsis) = (start..text.len() - end, start..shown.len() - end);
    let from = match range.start {
        at if at < cut.start => at,
        at if at < cut.end => ellipsis.end,
        at => at - cut.end + ellipsis.end,
    };
    let to = match range.end {
        at if at <= cut.start => at,
        at if at <= cut.end => ellipsis.end,
        at => at - cut.end + ellipsis.end,
    };
    from..to
}

/// Paints the block that stands for hidden text on one visual row.
pub fn cover(window: &mut Window, row: Bounds<Pixels>, font_size: Pixels) {
    // As tall as the letters it stands for, so rows stay apart.
    let height = (font_size * 1.25).min(row.size.height);
    let top = row.top() + (row.size.height - height) / 2.;
    let block = Bounds::new(point(row.left(), top), size(row.size.width, height));
    window.paint_quad(fill(block, palette::hidden_text()).corner_radii(px(3.)));
}

/// An editor, with blocks over its sensitive parts while they are hidden. It
/// takes the place the editor itself would take.
pub fn editor<M: InputModeKind>(state: &Entity<InputBaseState<M>>) -> impl IntoElement {
    covered_editor(state, false)
}

/// An [`editor`] that may hold a value known to be sensitive: then a block
/// covers its `whole` text, whatever it looks like.
pub fn covered_editor<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    whole: bool,
) -> impl IntoElement + use<M> {
    let covered = state.clone();
    let covers = canvas(
        |_, _, _| (),
        move |_, _, window, cx| {
            let state = covered.read(cx);
            // A password field shows dots already.
            if !is_hidden(cx) || state.presentation().is_masked() {
                return;
            }
            let Some((clip, rows)) = hidden_rows(state, whole) else {
                return;
            };
            let font_size = window.text_style().font_size;
            let font_size = font_size.to_pixels(window.rem_size());
            window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                for row in rows {
                    cover(window, row, font_size);
                }
            });
        },
    );
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .when(M::MULTI_LINE, |editor| editor.h_full())
        .child(state.clone())
        .child(covers.absolute().inset_0())
}

/// The visual rows of an editor's sensitive parts, or of its whole text, and
/// the box that text scrolls in, from its last layout.
fn hidden_rows<M: InputModeKind>(
    editor: &InputBaseState<M>,
    whole: bool,
) -> Option<(Bounds<Pixels>, Vec<Bounds<Pixels>>)> {
    let visible = editor.visible_row_range()?;
    let line_height = editor.line_height()?;
    let text = editor.text();
    let position = |at: usize| Some(editor.range_to_bounds(&(at..at))?.origin);
    let first = position(text.line_start_offset(visible.start))?;
    let input = editor.input_bounds();
    // Line numbers stand still while the text scrolls below them.
    let left = first.x - editor.scroll_offset().x;
    let clip = Bounds::from_corners(point(left, input.top()), input.bottom_right());
    let mut rows = Vec::new();
    let line = |row: usize| text.slice_line(row).to_string();
    let mut lines = Lines::below((0..visible.start).rev().map(line));
    for row in visible {
        let start = text.line_start_offset(row);
        let line = line(row);
        let all = 0..line.len();
        let parts = if whole {
            vec![all]
        } else {
            ranges(lines.read(&line))
        };
        for part in parts {
            let part = start + part.start..start + part.end;
            let bounds = Bounds::new(first, input.size);
            rows.extend(text_paint::row_bounds(bounds, line_height, &part, position));
        }
    }
    Some((clip, rows))
}

#[cfg(test)]
mod tests;
