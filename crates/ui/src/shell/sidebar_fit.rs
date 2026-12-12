//! Sizes the single Threads list so its "Show more" lands right above the
//! sidebar footer at any window height: as many threads as fit, no scroll,
//! and the height left over (under one row) spread between the rows.
use std::cell::Cell;

use gpui::{Pixels, ScrollHandle, Window, px};

/// Fewest threads the preview shows, however short the window.
const MIN_PREVIEW: usize = 3;

/// The last frame's single list and the preview it settled on.
#[derive(Default)]
pub(super) struct SidebarFit {
    limit: Cell<Option<usize>>,
    /// Height under one row that the collapsed list spreads between its rows.
    spare: Cell<f32>,
    /// The spread this frame drew in all, which [`Self::measure`] takes back
    /// out so the list's natural height never depends on its own spacing.
    drawn: Cell<f32>,
    shown: Cell<usize>,
    total: Cell<usize>,
    expanded: Cell<bool>,
}

impl SidebarFit {
    /// Threads the collapsed list shows; `fallback` until the first measure.
    pub(super) fn limit(&self, fallback: usize) -> usize {
        self.limit.get().unwrap_or(fallback)
    }

    /// Extra space for each of the collapsed list's `gaps` (0 when it isn't
    /// spread), so its rows fill the column down to "Show more". Whole pixels,
    /// so layout draws exactly what was measured and the list never jitters.
    pub(super) fn row_spread(&self, gaps: usize) -> f32 {
        let spread = if gaps == 0 || self.expanded.get() || self.shown.get() >= self.total.get() {
            0.
        } else {
            (self.spare.get() / gaps as f32).floor()
        };
        self.drawn.set(spread * gaps as f32);
        spread
    }

    /// Whether the list is collapsed to fit its column ("Show more" drawn),
    /// so it has nothing to scroll.
    pub(super) fn collapsed(&self) -> bool {
        !self.expanded.get() && self.shown.get() < self.total.get()
    }

    /// What the list drew this frame, for [`Self::measure`] to compare.
    pub(super) fn record(&self, shown: usize, total: usize, expanded: bool) {
        self.shown.set(shown);
        self.total.set(total);
        self.expanded.set(expanded);
    }

    /// Settles the limit and the spare height from where the list ended
    /// (`list_bottom`, window coordinates) against the bottom of the scroll
    /// viewport. Asks for one more frame only when either moved, so it
    /// converges and stops.
    pub(super) fn measure(
        &self,
        list_bottom: Pixels,
        scroll: &ScrollHandle,
        row_pitch: f32,
        toggle_pitch: f32,
        window: &mut Window,
    ) {
        let (shown, total) = (self.shown.get(), self.total.get());
        let viewport = scroll.bounds();
        if self.expanded.get() || total == 0 || viewport.size.height <= px(0.) {
            if self.spare.replace(0.) != 0. {
                window.refresh();
            }
            return;
        }
        // The button is drawn only while rows are hidden.
        let toggle_drawn = shown < total;
        // Free space under the list, as if unscrolled and with no spread.
        let bottom = f32::from(list_bottom - scroll.offset().y) - self.drawn.get();
        let free = f32::from(viewport.bottom()) - bottom;
        // Room for rows if no button were drawn.
        let open = free + if toggle_drawn { toggle_pitch } else { 0. };
        let hidden = (total - shown) as f32 * row_pitch;
        let current = self.limit.get();
        let (limit, spare) = if open >= hidden {
            // The whole list fits: no button, and a larger limit is kept so
            // it never creeps.
            (current.map_or(total, |limit| limit.max(total)), 0.)
        } else {
            // Rows are hidden, so reserve the button's place first.
            let room = open - toggle_pitch;
            let fit = (shown as isize + (room / row_pitch).floor() as isize)
                .clamp(MIN_PREVIEW.min(total - 1) as isize, (total - 1) as isize)
                as usize;
            let leftover = room - (fit as f32 - shown as f32) * row_pitch;
            (fit, leftover.max(0.).floor())
        };
        let moved = current != Some(limit) || (self.spare.get() - spare).abs() >= 1.;
        if moved {
            self.limit.set(Some(limit));
            self.spare.set(spare);
            window.refresh();
        }
    }
}
