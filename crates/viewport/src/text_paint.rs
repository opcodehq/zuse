//! Painting on parts of a text: where a byte range is on screen, one visual
//! row at a time, and its share of the text's runs.

use gpui::{
    Bounds, LineLayout, Pixels, Point, TextAlign, TextLayout, TextRun, Window, point, px, size,
};
use std::ops::Range;

/// The part of a range on one visual row.
pub struct TextRow<'a> {
    pub bounds: Bounds<Pixels>,
    pub text: &'a LineLayout,
    /// Bytes of `text` in the range.
    pub range: Range<usize>,
    /// Where the baseline of `text` would start, were it not wrapped.
    pub origin: Point<Pixels>,
}

/// Every visual row of `range`, following the text's alignment, as in the
/// centered and right-aligned columns of a table.
pub fn each_row(
    window: &mut Window,
    layout: &TextLayout,
    range: &Range<usize>,
    mut paint: impl FnMut(&mut Window, TextRow),
) {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let align = window.text_style().text_align;
    let mut top = bounds.top();
    let mut line_start = 0;
    for line in layout.line_layouts() {
        let text = &line.unwrapped_layout;
        let baseline = (line_height - text.ascent - text.descent) / 2. + text.ascent;
        let wraps = line
            .wrap_boundaries
            .iter()
            .map(|wrap| text.runs[wrap.run_ix].glyphs[wrap.glyph_ix].index);
        let mut row_start = 0;
        for row_end in wraps.chain([text.len]) {
            let start = range.start.saturating_sub(line_start).max(row_start);
            let end = range.end.saturating_sub(line_start).min(row_end);
            if start < end {
                // Where this visual row begins, in the unwrapped line.
                let row_x = text.x_for_index(row_start);
                let spare = bounds.size.width - (text.x_for_index(row_end) - row_x);
                let left = bounds.left() - row_x
                    + match align {
                        TextAlign::Left => px(0.0),
                        TextAlign::Center => spare / 2.,
                        TextAlign::Right => spare,
                    };
                let from = text.x_for_index(start);
                let row = TextRow {
                    bounds: Bounds::new(
                        point(left + from, top),
                        size(text.x_for_index(end) - from, line_height),
                    ),
                    text,
                    range: start..end,
                    origin: point(left, top + baseline),
                };
                paint(window, row);
            }
            row_start = row_end;
            top += line_height;
        }
        line_start += text.len + 1;
    }
}

/// The box of each visual row of `range` in text that only says where a byte
/// is. `bounds` is the text's own box.
pub fn row_bounds(
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    range: &Range<usize>,
    position_for_index: impl Fn(usize) -> Option<Point<Pixels>>,
) -> Vec<Bounds<Pixels>> {
    let mut rects = Vec::new();
    let mut cur = range.start;
    // Walk the range one visual row at a time: find the furthest index that
    // still sits on the current row (binary search over glyph positions).
    let mut guard = 0;
    while cur < range.end && guard < 256 {
        guard += 1;
        let Some(mut p1) = position_for_index(cur) else {
            break;
        };
        // GPUI gives a soft-wrap boundary upstream affinity: the boundary
        // index is reported at the end of the preceding visual row. When the
        // following byte advances to a lower row, `cur` is also the start of
        // that row; use its downstream position for the range start.
        if let Some(after) = position_for_index(cur.saturating_add(1))
            && after.y > p1.y
        {
            p1 = point(bounds.left(), after.y);
        }
        // `seg_end` closes the box on this row; `next` is the first index on
        // the following row. A soft-wrap boundary belongs to both rows, so it
        // closes this rectangle with upstream affinity and starts the next
        // rectangle with the downstream correction above.
        let (seg_end, next) = match position_for_index(range.end) {
            Some(pe) if pe.y == p1.y => (range.end, range.end),
            _ => {
                // Largest ix on this row (probes stay on char boundaries only
                // at the ends; intermediate probes just need a y).
                let (mut lo, mut hi) = (cur, range.end);
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    match position_for_index(mid) {
                        Some(pm) if pm.y == p1.y => lo = mid,
                        _ => hi = mid,
                    }
                }
                (lo, lo)
            }
        };
        if let Some(p2) = position_for_index(seg_end)
            && p2.x > p1.x
        {
            rects.push(Bounds::new(p1, size(p2.x - p1.x, line_height)));
        }
        if next <= cur {
            break;
        }
        cur = next;
    }
    rects
}

/// Multiply each span's opacity into the runs' paint colors, splitting runs at
/// span boundaries. Fonts, lengths, and text are untouched — the total run
/// length is preserved exactly, so shaping and wrapping cannot change.
pub fn with_opacity(runs: Vec<TextRun>, spans: &[(Range<usize>, f32)]) -> Vec<TextRun> {
    if spans.is_empty() || spans.iter().all(|(_, a)| *a >= 1.0) {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + spans.len() * 2);
    let mut pos = 0usize;
    for run in runs {
        let (start, end) = (pos, pos + run.len);
        pos = end;
        let mut cuts = vec![start, end];
        for (r, _) in spans {
            if r.start > start && r.start < end {
                cuts.push(r.start);
            }
            if r.end > start && r.end < end {
                cuts.push(r.end);
            }
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (s, e) = (w[0], w[1]);
            let mut piece = run.clone();
            piece.len = e - s;
            if let Some(alpha) = spans
                .iter()
                .find(|(r, _)| r.start <= s && e <= r.end)
                .map(|(_, a)| *a)
                && alpha < 1.0
            {
                piece.color = piece.color.opacity(alpha);
                piece.background_color = piece.background_color.map(|c| c.opacity(alpha));
                if let Some(u) = &mut piece.underline {
                    u.color = u.color.map(|c| c.opacity(alpha));
                }
                if let Some(st) = &mut piece.strikethrough {
                    st.color = st.color.map(|c| c.opacity(alpha));
                }
            }
            out.push(piece);
        }
    }
    out
}
