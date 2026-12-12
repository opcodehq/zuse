//! Streaming fade veil for GPUI text: the chunk tracking lives in
//! `zuse-veil` (shared with the voice captions on desktop and mobile); this
//! module recolors GPUI text runs with its spans.
//!
//! [`apply_veil`] multiplies the fading alpha into the `TextRun` colors
//! covering each chunk. This is paint-only by construction: a color-only run
//! split cannot change layout — gpui shapes text through cosmic-text, whose
//! `Attrs::compatible` ignores color/metadata, so adjacent same-font runs are
//! shaped as one contiguous word even across the split (kerning and ligatures
//! survive; wrapping is byte-identical to the unsplit render).

use gpui::TextRun;
pub use zuse_veil::{RowVeil, VeilSpan, slice_spans};

/// Multiply veil opacities into the runs' paint colors, splitting runs at span
/// boundaries. Fonts, lengths, and text are untouched — the total run length is
/// preserved exactly, so shaping and wrapping cannot change (see module docs).
pub fn apply_veil(runs: Vec<TextRun>, spans: &[VeilSpan]) -> Vec<TextRun> {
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
