//! Streaming fade veil — per-appended-chunk opacity over already-committed text.
//!
//! The desktop app (docs/research/mugen-pretext.md §2e) commits streamed text to
//! layout instantly and dissolves a purely cosmetic veil over the newly arrived
//! characters. This crate is the renderer-agnostic part, shared by the desktop
//! transcript (`zuse-ui`, which recolors GPUI text runs) and the voice call
//! captions on desktop and mobile:
//!
//! - [`ElemVeil`] tracks, per rendered text element, the previously rendered
//!   flat text. Each append registers the new byte range as a chunk with its
//!   arrival time; a fast stream keeps several chunks fading concurrently (a
//!   rolling veil). A chunk fades exactly once — already-faded text never
//!   re-animates, and a fully settled element returns no spans at all.
//! - [`CaptionVeil`] veils a live caption shown as the tail of a long
//!   utterance, and fades the previous utterance out when the speaker turn
//!   changes.
//!
//! Constants and curve match mugen-markdown's web `FadePainter` (the engine the
//! desktop app ships): per-chunk duration adapts to the stream's cadence — an
//! EMA of inter-append gaps, `duration = clamp(ema × 3, 120ms, 400ms)` — the
//! dissolve eases with `veil = (1 − p)^1.6` (text alpha `1 − veil`), and a
//! backed-up stream (3+ concurrent chunks) gets a small speed boost. **Zero
//! translate** — opacity only, per the "no positional offset on streamed
//! content" rule.

mod caption;
pub use caption::{CAPTION_EXIT_MS, CaptionFrame, CaptionVeil, caption_tail};

use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

/// EMA seed for the inter-append gap (mugen `EMA_SEED_MS`).
pub const VEIL_EMA_SEED_MS: f32 = 160.0;
/// Duration clamp (mugen `MIN_FADE_MS` / `MAX_FADE_MS`).
pub const VEIL_MIN_FADE_MS: f32 = 120.0;
pub const VEIL_MAX_FADE_MS: f32 = 400.0;
/// Dissolve exponent (mugen: `alpha = (1 - p) ** 1.6`).
pub const VEIL_CURVE_POW: f32 = 1.6;
/// Gap clamp feeding the EMA (mugen: `min(gap, 1000)`).
const VEIL_GAP_CLAMP_MS: f32 = 1000.0;

/// One appended chunk of text mid-fade.
#[derive(Debug, Clone)]
struct Chunk {
    /// Byte range in the element's flat text.
    range: Range<usize>,
    started: Instant,
    /// Fade duration fixed at arrival from the cadence EMA.
    duration_ms: f32,
}

/// A veiled byte range and its current opacity (0..1).
pub type VeilSpan = (Range<usize>, f32);

/// Text alpha for a fade progress `p` (0..1): the veil dissolves as
/// `(1 − p)^1.6`, so the text shows through at `1 − veil`. Pure.
pub fn veil_opacity(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powf(VEIL_CURVE_POW)
}

/// Chunk fade duration for the current inter-append EMA (mugen:
/// `min(MAX, max(MIN, ema * 3))`).
pub fn veil_duration_ms(ema_ms: f32) -> f32 {
    (ema_ms * 3.0).clamp(VEIL_MIN_FADE_MS, VEIL_MAX_FADE_MS)
}

/// Fast-stream boost: 3+ chunks fading concurrently speed up by 30% each
/// (mugen: `1 + 0.3 * max(0, veils.length - 2)`).
pub fn veil_boost(active_chunks: usize) -> f32 {
    1.0 + 0.3 * active_chunks.saturating_sub(2) as f32
}

/// EMA update on a new append gap (mugen: `ema*0.7 + min(gap,1000)*0.3`).
pub fn veil_ema_next(ema_ms: f32, gap_ms: f32) -> f32 {
    ema_ms * 0.7 + gap_ms.min(VEIL_GAP_CLAMP_MS) * 0.3
}

/// Per-element chunk tracker: remembers the last rendered flat text and fades
/// every newly appended suffix exactly once.
#[derive(Debug)]
pub struct ElemVeil {
    prev: String,
    chunks: Vec<Chunk>,
    /// EMA of inter-append gaps (drives per-chunk durations).
    ema_ms: f32,
    last_append: Option<Instant>,
}

impl Default for ElemVeil {
    fn default() -> Self {
        Self {
            prev: String::new(),
            chunks: Vec::new(),
            ema_ms: VEIL_EMA_SEED_MS,
            last_append: None,
        }
    }
}

/// Longest common prefix length, snapped back to a char boundary.
fn common_prefix(a: &str, b: &str) -> usize {
    let mut p = a
        .as_bytes()
        .iter()
        .zip(b.as_bytes())
        .take_while(|(x, y)| x == y)
        .count();
    while p > 0 && !b.is_char_boundary(p) {
        p -= 1;
    }
    p
}

impl ElemVeil {
    /// Adopt `text` as the committed baseline without fading it — the attach
    /// semantics of mugen's `FadePainter.attach` (`length =
    /// chromeFreeLength(content)`): content already on screen when the painter
    /// attaches never animates; only later appends do.
    fn seed(&mut self, text: &str) {
        self.prev.clear();
        self.prev.push_str(text);
    }

    /// Advance to `text` at `now`: registers a fading chunk for newly appended
    /// bytes, prunes settled chunks, and returns the active spans. Idempotent
    /// for unchanged text — safe to call once per frame (or twice, when a row
    /// is both measured and painted).
    pub fn advance(&mut self, text: &str, now: Instant) -> Vec<VeilSpan> {
        if text != self.prev {
            // Non-append rewrites (the incremental parser re-deriving a block's
            // flat text — e.g. `**bold` collapsing into a bold run) keep the
            // common prefix's committed fades and re-veil only the changed tail.
            let p = common_prefix(&self.prev, text);
            self.chunks.retain_mut(|c| {
                c.range.end = c.range.end.min(p);
                c.range.start < c.range.end
            });
            if text.len() > p {
                // Cadence-adaptive duration (mugen FadePainter): update the
                // EMA with the gap since the previous append.
                if let Some(last) = self.last_append {
                    let gap = now.saturating_duration_since(last).as_secs_f32() * 1000.0;
                    self.ema_ms = veil_ema_next(self.ema_ms, gap);
                }
                self.last_append = Some(now);
                self.chunks.push(Chunk {
                    range: p..text.len(),
                    started: now,
                    duration_ms: veil_duration_ms(self.ema_ms),
                });
            }
            self.prev.clear();
            self.prev.push_str(text);
        }
        let boost = veil_boost(self.chunks.len());
        self.chunks.retain(|c| {
            let elapsed = now.saturating_duration_since(c.started).as_secs_f32() * 1000.0;
            elapsed * boost < c.duration_ms
        });
        let boost = veil_boost(self.chunks.len());
        self.chunks
            .iter()
            .map(|c| {
                let elapsed = now.saturating_duration_since(c.started).as_secs_f32() * 1000.0;
                let progress = (elapsed * boost / c.duration_ms).clamp(0.0, 1.0);
                (c.range.clone(), veil_opacity(progress))
            })
            .collect()
    }

    /// Any chunk still fading (as of the last [`advance`](Self::advance))?
    pub fn is_fading(&self) -> bool {
        !self.chunks.is_empty()
    }
}

/// Veil state for one live streaming row, keyed by the render tree's stable
/// per-element discriminator (top-level block ix / nested ix scheme — stable
/// across appends because the incremental parser only reparses the tail).
#[derive(Debug, Default)]
pub struct RowVeil {
    elems: HashMap<usize, ElemVeil>,
    /// Attach pass in progress: elements first seen while seeding adopt their
    /// current text as the committed baseline instead of fading it in. Set for
    /// rows that already carried text when the transcript (re)attached to the
    /// chat — switching back to a streaming session must not dissolve the
    /// whole existing reply (user report; mugen's `FadePainter.attach` baseline).
    seeding: bool,
}

impl RowVeil {
    /// A veil whose first render pass seeds baselines instead of fading.
    pub fn seeded() -> Self {
        Self {
            elems: HashMap::new(),
            seeding: true,
        }
    }

    /// The attach pass is over — elements that appear from here on are newly
    /// streamed content and fade normally.
    pub fn finish_seeding(&mut self) {
        self.seeding = false;
    }

    pub fn advance(&mut self, elem: usize, text: &str, now: Instant) -> Vec<VeilSpan> {
        if self.seeding && !self.elems.contains_key(&elem) {
            let mut baseline = ElemVeil::default();
            baseline.seed(text);
            self.elems.insert(elem, baseline);
            return Vec::new();
        }
        self.elems.entry(elem).or_default().advance(text, now)
    }

    /// Any element still fading? Drives the once-per-frame repaint request.
    pub fn is_fading(&self) -> bool {
        self.elems.values().any(ElemVeil::is_fading)
    }
}

/// Intersect spans with `[start, end)` and shift them to local offsets — used
/// by per-line code rendering where chunks are tracked on the whole code text.
pub fn slice_spans(spans: &[VeilSpan], start: usize, end: usize) -> Vec<VeilSpan> {
    spans
        .iter()
        .filter_map(|(r, a)| {
            let s = r.start.max(start);
            let e = r.end.min(end);
            (s < e).then(|| (s - start..e - start, *a))
        })
        .collect()
}
