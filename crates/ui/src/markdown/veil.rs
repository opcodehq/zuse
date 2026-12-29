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

pub use zuse_veil::{RowVeil, VeilSpan, slice_spans};
pub use zuse_viewport::text_paint::with_opacity as apply_veil;
