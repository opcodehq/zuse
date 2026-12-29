//! The cards that are one big picture.
use super::*;
use crate::dither::{Shade, ramp};
use chrono::NaiveDate;
use zuse_protocol::{
    presentation::intern_mascots::Act,
    wrapped::{InternFace, PullRequests},
};

/// Of tokens: a novel has about 90,000 words, of about 0.75 tokens each.
const NOVEL: u64 = 120_000;

/// How much of an Intern's pass lies under the next one.
const UNDER: f32 = 32.;

impl Artist<'_> {
    /// The year, glowing like the light on the website.
    pub(super) fn opening(&self) -> Poster {
        const CELL: f32 = 8.;
        let year = format!("{:04}", self.told.year);
        let (century, rest) = year.split_at(year.len() - 2);
        let glow = |blur: f32| {
            let mut digits = self.canvas(INK);
            digits.put(format_args!(
                r#"<filter id="glow" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="{blur}"/></filter><g filter="url(#glow)">"#
            ));
            for (part, baseline) in [(century, 664.), (rest, 1150.)] {
                digits.write(line(part, (66., baseline), 660., INK));
            }
            digits.put(format_args!("</g>"));
            digits.coverage(CELL)
        };
        let (near, far, digits) = (glow(26.), glow(60.), glow(0.1));

        let mut canvas = self.poster(INK, PAPER);
        canvas.dither(
            area(0., 0., WIDTH, HEIGHT),
            CELL,
            [CITRON, COBALT],
            |x, y| {
                // What lies further from the digits shines through what is nearer.
                let dark = [far(x, y) * 0.7, near(x, y) * 0.42, digits(x, y)]
                    .iter()
                    .fold(1., |dark, light| dark * (1. - light));
                let framed = ramp(y, 124., 200.) * (1. - ramp(y, 1146., 1200.));
                Shade {
                    amount: (1. - dark) * framed * (1. - 0.5 * ramp(y, 880., 1200.)),
                    // From the upper left to the lower right.
                    second: ramp(((x - 180.) * 0.68 + (y - 320.) * 0.73) / 1030., 0.34, 0.8),
                }
            },
        );
        let lead = text::opening_lead(&self.words.0);
        canvas.write(line(&lead, (MARGIN, 1284.), 68., PAPER).within(ACROSS));
        Poster {
            name: "year",
            alt: sentence([&lead, &year]),
            canvas,
        }
    }

    /// Every token, month by month.
    pub(super) fn tokens(&self) -> Option<Poster> {
        const FLOOR: f32 = 1248.;
        const EDGE: f32 = 9.;
        let words = self.words;
        let spent = self.told.spent()?;
        // The hill stays below the words, which leave more room to the right.
        let room = |month: usize| match month {
            0..5 => 510.,
            5..10 => 600.,
            _ => 740.,
        };
        let height = spent
            .tokens
            .iter()
            .enumerate()
            .map(|(month, tokens)| room(month) / *tokens as f32)
            .fold(f32::MAX, f32::min);
        let top = |x: f32| {
            let along = x / WIDTH * 11.;
            let month = (along as usize).min(10);
            let [before, after] = [month, month + 1].map(|m| spent.tokens[m] as f32 * height);
            let share = along - month as f32;
            before + (after - before) * share * share * (3. - 2. * share)
        };
        let mut canvas = self.poster(INK, PAPER);
        let hill = area(0., FLOOR - 750., WIDTH, 750.);
        canvas.dither(hill, 6., [CITRON, COBALT], |x, y| {
            let deep = y - (hill.height - top(x));
            Shade {
                amount: match deep {
                    ..0. => 0.,
                    ..EDGE => 1.,
                    _ => 1. - 0.84 * ramp(y, 60., hill.height),
                },
                second: ramp(x, WIDTH * 0.45, WIDTH),
            }
        });
        for (month, along) in [(1, 0.), (4, 3.), (7, 6.), (10, 9.)] {
            let name = NaiveDate::from_ymd_opt(self.told.year, month, 1)?;
            let name = words.month(name).to_uppercase();
            let label = line(&name, (MARGIN + ACROSS * along / 11., 1306.), 24., PAPER)
                .mono()
                .within(170.);
            canvas.write(if month == 1 { label } else { label.centered() });
        }
        let head = Head {
            lead: text::tokens_lead(&words.0),
            figure: words.tokens(spent.tokens.iter().sum()),
            unit: text::tokens_unit(&words.0),
            ..Head::default()
        };
        head.draw(&mut canvas, PAPER, 336.);
        Some(Poster {
            name: "tokens",
            alt: head.in_words(),
            canvas,
        })
    }

    /// What the models wrote, as a pile of books.
    pub(super) fn novels(&self) -> Option<Poster> {
        const MOST: u64 = 16;
        const ENOUGH: u64 = 3;
        const PILE: f32 = 476.;
        const FLOOR: f32 = 1254.;
        let words = self.words;
        let written = self.told.spent()?.written;
        let novels = (written + NOVEL / 2) / NOVEL;
        if novels < ENOUGH {
            return None;
        }
        let mut steps =
            (0..).flat_map(|zeros| [4, 8, 10, 20].map(|step| step * 10_u64.pow(zeros) / 4));
        let each = steps.find(|each| novels.div_ceil(*each) <= MOST)?;
        let books = novels.div_ceil(each);
        let thick = (PILE / books as f32).min(60.).floor();

        let mut canvas = self.poster(PAPER, INK);
        for book in 0..books {
            // No two in a row are alike.
            let wide = 560. + (book * 97 % 160) as f32;
            let x = 184. + (book * 37 % 23) as f32 * 2.;
            let spine = area(x, FLOOR - (book + 1) as f32 * thick, wide, thick - 2.);
            let (cover, shadow) = match book % 5 {
                2 => (INK, PAPER),
                4 => (CITRON, INK),
                _ => (SHEET, INK),
            };
            canvas.rect(spine, 4., INK);
            let inside = area(x + 3., spine.y + 3., wide - 6., thick - 8.);
            canvas.rect(inside, 2., cover);
            let shaded = area(x + 4., spine.y + 4., wide - 8., thick - 10.);
            canvas.shade(shaded, 4., shadow, |x, _| 0.62 * ramp(x / wide, 0.45, 1.));
            for band in [32., 46.] {
                canvas.rect(area(x + band, inside.y, 6., inside.height), 0., shadow);
            }
        }
        let top = FLOOR - books as f32 * thick;
        canvas.mascot(
            ("squire", VIOLET),
            stance(Act::Idle, (500., top - 88.), 256.),
        );
        let key = text::novels_key(&words.0, each as i64, words.0.number(each as i64));
        canvas.write(
            line(&key, (WIDTH / 2., 1306.), LABEL, INK)
                .centered()
                .within(ACROSS)
                .quiet(),
        );
        let about = words.0.number(novels as i64);
        let head = Head {
            lead: text::novels_lead(&words.0),
            figure: words.tokens(written),
            unit: text::novels_unit(&words.0, novels as i64, about),
            ..Head::default()
        };
        head.draw(&mut canvas, INK, 260.);
        Some(Poster {
            name: "novels",
            alt: head.in_words(),
            canvas,
        })
    }

    /// The most used one in a frame, the next two on the wall below it.
    pub(super) fn models(&self) -> Option<Poster> {
        let words = self.words;
        let models = self.told.models();
        let ((first, turns), others) = models.split_first()?;
        let others = &others[..others.len().min(2)];
        let mut canvas = self.poster(PAPER, INK);
        let middle = WIDTH / 2.;
        let title = text::models_title(&words.0);
        canvas.write(
            line(&title, (middle, 214.), 60., INK)
                .centered()
                .within(ACROSS),
        );

        // Alone on the wall it hangs a bit lower.
        let y = if others.is_empty() { 370. } else { 268. };
        let photo = area(middle - 252., y + 28., 504., 528.);
        canvas.rect(area(middle - 280., y, 560., 584.), 0., INK);
        canvas.rect(photo, 0., CITRON);
        canvas.shade(photo, 6., INK, |x, y| {
            0.85 * ramp((x - 252.).hypot(y - 244.), 180., 410.)
        });
        canvas.mascot(("ace", VIOLET), stance(Act::Done, (middle, y + 294.), 464.));
        canvas.write(
            line(first, (middle, y + 682.), 72., INK)
                .centered()
                .within(ACROSS),
        );
        let share = self.share_of_turns(*turns);
        canvas.write(
            line(&share.to_uppercase(), (middle, y + 732.), LABEL, INK)
                .mono()
                .centered()
                .within(ACROSS),
        );
        let mut alt = vec![format!("{title}: {first}, {share}")];
        let seats: &[f32] = match others.len() {
            2 => &[278., 802.],
            _ => &[middle],
        };
        for (((model, turns), x), mascot) in others.iter().zip(seats).zip(["shade", "squire"]) {
            canvas.rect(area(x - 88., 1050., 176., 176.), 0., INK);
            canvas.rect(area(x - 76., 1062., 152., 152.), 0., SHEET);
            canvas.mascot((mascot, LIME), stance(Act::Idle, (*x, 1138.), 140.));
            canvas.write(line(model, (*x, 1264.), 30., INK).centered().within(440.));
            let share = self.share_of_turns(*turns);
            canvas.write(
                line(&share.to_uppercase(), (*x, 1302.), 24., INK)
                    .mono()
                    .centered()
                    .within(440.)
                    .quiet(),
            );
            alt.push(format!("{model}, {share}"));
        }
        Some(Poster {
            name: "models",
            alt: alt.join(". "),
            canvas,
        })
    }

    pub(super) fn pull_requests(&self) -> Option<Poster> {
        let w = &self.words.0;
        let PullRequests { opened, merged } = self.told.pull_requests()?;
        let mut canvas = self.poster(CITRON, INK);
        if merged.is_some_and(|merged| merged > 0) {
            self.stamp(&mut canvas, &text::pull_requests_stamp(w));
        } else {
            canvas.mascot(
                ("rogue", VIOLET),
                stance(Act::Idle, (780., 1060.), 440.).leaning(6.),
            );
        }
        let head = Head {
            lead: text::pull_requests_lead(w),
            figure: self.words.number(opened),
            unit: text::pull_requests_unit(w, opened),
            detail: merged
                .map(|merged| text::pull_requests_detail(w, self.words.number(merged)))
                .unwrap_or_default(),
        };
        head.draw(&mut canvas, INK, 400.);
        Some(Poster {
            name: "pull-requests",
            alt: head.in_words(),
            canvas,
        })
    }

    /// `word` from a stamp that did not touch the paper everywhere.
    fn stamp(&self, canvas: &mut Canvas, word: &str) {
        const CELL: f32 = 4.;
        let (wide, high) = (936., 400.);
        let mut rubber = self.canvas(CITRON);
        for (inset, width) in [(12., 24.), (44., 6.)] {
            rubber.put(format_args!(
                r##"<rect x="{inset}" y="{inset}" width="{}" height="{}" rx="{}" fill="none" stroke="#000" stroke-width="{width}"/>"##,
                wide - 2. * inset,
                high - 2. * inset,
                56. - inset * 0.7,
            ));
        }
        let size = rubber.fit(&word.to_uppercase(), 190., wide - 150.);
        let at = (wide / 2., high / 2. + size * 0.36);
        rubber.write(line(&word.to_uppercase(), at, size, INK).centered());
        let inked = rubber.coverage(CELL);
        let place = area(MARGIN, 852., wide, high);
        canvas.turned(-6., (WIDTH / 2., 1050.), |canvas| {
            canvas.shade(place, CELL, INK, |x, y| {
                let bare = [(120., 380., 320., 0.7), (820., 40., 340., 0.55)];
                let touched = bare.iter().fold(1., |left, (at, down, reach, worn)| {
                    left * (1. - worn * (1. - ramp((x - at).hypot(y - down), 0., *reach)))
                });
                inked(x, y) * touched
            });
        });
    }

    /// A pass for each of them.
    pub(super) fn interns(&self) -> Option<Poster> {
        const MOST: usize = 4;
        const FLOOR: f32 = 1270.;
        let words = self.words;
        let interns = self.told.interns()?;
        let shown = &interns.faces[..interns.faces.len().min(MOST)];
        let mut canvas = self.poster(PAPER, INK);
        let count = shown.len() as f32;
        let width = ((ACROSS + UNDER * (count - 1.)) / count).min(420.);
        let left = (WIDTH - count * (width - UNDER) - UNDER) / 2.;
        let mut named = Vec::new();
        for (index, (face, turns)) in shown.iter().enumerate() {
            let did = sentence([&words.number(*turns), &text::turns_unit(&words.0, *turns)]);
            let height = width + 130.;
            let x = left + index as f32 * (width - UNDER);
            let badge = area(x, FLOOR - height, width, height);
            let lean = if index % 2 == 0 { -2.5 } else { 2.5 };
            canvas.turned(lean, (x + width / 2., FLOOR), |canvas| {
                pass_of(canvas, face, &did, badge, index);
            });
            named.push(format!("{} {did}", face.name));
        }
        let head = Head {
            lead: text::interns_lead(&words.0),
            figure: words.number(interns.turns),
            unit: text::turns_unit(&words.0, interns.turns),
            detail: text::interns_detail(
                &words.0,
                words.duration(interns.worked_ms),
                words.percent(self.told.share(interns.turns)),
            ),
        };
        head.draw(&mut canvas, INK, 336.);
        Some(Poster {
            name: "interns",
            alt: format!("{}. {}", head.in_words(), named.join(", ")),
            canvas,
        })
    }
}

fn pass_of(canvas: &mut Canvas, face: &InternFace, did: &str, badge: Area, index: usize) {
    const INSET: f32 = 14.;
    let inside = badge.width - 2. * INSET;
    let middle = badge.x + badge.width / 2.;
    paperwork::sheet(canvas, badge, 28.);
    let photo = area(badge.x + INSET, badge.y + INSET, inside, inside);
    canvas.clipped(photo, 18., |canvas| {
        canvas.rect(photo, 0., CITRON);
        canvas.shade(photo, 6., INK, |_, y| 0.8 * ramp(y / inside, 0.2, 1.));
        let act = [Act::Replying, Act::Done, Act::Idle][index % 3];
        let at = (middle, photo.y + inside * 0.54);
        canvas.intern(face, stance(act, at, inside * 0.86));
    });
    let below = photo.y + inside;
    for (words, y, size) in [(face.name.as_str(), 50., 42.), (did, 90., 28.)] {
        canvas.write(
            line(words, (middle, below + y), size, INK)
                .centered()
                .within(inside - 2. * UNDER),
        );
    }
}
