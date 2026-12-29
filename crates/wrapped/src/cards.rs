//! The cards: agents are interns, so the year arrives as posters and office
//! paperwork, drawn from its own numbers.
//!
//! None has a place for a project, a computer or a path, and only the expense
//! report has one for money.
mod paperwork;
mod posters;

use crate::{canvas::*, style::Style, told::Told, words::Words};
use zuse_i18n::messages::wrapped as text;
use zuse_protocol::presentation::WEBSITE;

/// The brand has three colours, and every card stands on one of them or on
/// the desk its paper lies on.
const CITRON: Color = 0xe6f451;
const INK: Color = 0x101010;
const PAPER: Color = 0xf2f2ef;
const DESK: Color = 0xe3e3de;
/// The sheets lying there.
const SHEET: Color = 0xffffff;
/// The far end of the website's light.
const COBALT: Color = 0x3b5bfd;

/// What colour a mascot has: citron's neighbour, or violet next to citron.
const LIME: &str = "lime";
const VIOLET: &str = "violet";

const LEAD: f32 = 214.;
/// A line about the figure, and the smaller labels.
const DETAIL: f32 = 36.;
const LABEL: f32 = 26.;

/// A finished drawing.
pub struct Poster {
    pub name: &'static str,
    /// For people who cannot see it.
    pub alt: String,
    pub canvas: Canvas,
}

/// A line, a giant figure, what it counts and a line about it.
#[derive(Default)]
struct Head {
    lead: String,
    figure: String,
    unit: String,
    detail: String,
}

impl Head {
    fn draw(&self, canvas: &mut Canvas, ink: Color, size: f32) {
        let size = canvas.fit(&self.figure, size, ACROSS);
        let figure = LEAD + size * 0.78 + 24.;
        canvas.write(line(&self.lead, (MARGIN, LEAD), 48., ink).within(ACROSS));
        // The first letter's own margin grows with it.
        canvas.write(line(&self.figure, (MARGIN - size * 0.04, figure), size, ink).within(ACROSS));
        // Below the comma of a long number.
        let hangs = if self.figure.contains(',') { 0.15 } else { 0. };
        let unit = figure + 84. + size * hangs;
        canvas.write(line(&self.unit, (MARGIN, unit), 68., ink).within(ACROSS));
        canvas.write(
            line(&self.detail, (MARGIN, unit + 60.), DETAIL, ink)
                .within(ACROSS)
                .quiet(),
        );
    }

    fn in_words(&self) -> String {
        let parts = [&self.lead, &self.figure, &self.unit, &self.detail];
        sentence(parts.map(String::as_str))
    }
}

fn sentence<const N: usize>(parts: [&str; N]) -> String {
    let said = parts.into_iter().filter(|part| !part.is_empty());
    said.collect::<Vec<_>>().join(" ")
}

fn website() -> &'static str {
    WEBSITE.trim_start_matches("https://www.")
}

pub struct Artist<'a> {
    pub words: &'a Words,
    pub told: &'a Told,
    pub style: Style,
    /// The app and the year, on top of every card.
    pub name: String,
}

impl Artist<'_> {
    /// Every card there is enough behind, in the order they are told.
    pub fn posters(&self) -> Vec<Poster> {
        [
            Some(self.opening()),
            Some(self.pass()),
            Some(self.review()),
            self.tokens(),
            self.novels(),
            self.expenses(),
            self.time_card(),
            self.models(),
            self.attendance(),
            self.pull_requests(),
            self.interns(),
            Some(self.certificate()),
            Some(self.receipt()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn canvas(&self, ground: Color) -> Canvas {
        Canvas::new(self.words.0.locale(), ground)
    }

    /// `ground` with the app's name and website on top in `ink`.
    fn poster(&self, ground: Color, ink: Color) -> Canvas {
        let mut canvas = self.canvas(ground);
        canvas.mark(area(MARGIN, 66., 44., 44.), ink);
        canvas.write(line(&self.name, (MARGIN + 58., 99.), 32., ink));
        canvas.write(line(website(), (WIDTH - MARGIN, 99.), 32., ink).ended());
        canvas
    }

    /// Clock hours agents worked, whole ones.
    fn hours(&self) -> u64 {
        self.told.worked_ms() / crate::told::HOUR_MS
    }

    fn share_of_turns(&self, turns: u32) -> String {
        let percent = self.words.percent(self.told.share(turns));
        text::share_of_turns(&self.words.0, percent)
    }
}
