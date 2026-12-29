//! The cards that are a form, a pass or a receipt.
use super::*;
use crate::dither::ramp;
use chrono::{Datelike, NaiveDate};
use zuse_protocol::presentation::intern_mascots::Act;

/// A sheet lying on the card, with its shadow.
pub(super) fn sheet(canvas: &mut Canvas, place: Area, round: f32) {
    canvas.put(format_args!(
        r##"<rect x="{}" y="{}" width="{}" height="{}" rx="{round}" fill="#000" fill-opacity="0.1"/>"##,
        place.x + 6.,
        place.y + 14.,
        place.width,
        place.height,
    ));
    canvas.rect(place, round, SHEET);
}

fn rule(canvas: &mut Canvas, x: f32, y: f32, width: f32) {
    canvas.rect(area(x, y, width, 2.), 0., mix(SHEET, INK, 0.18));
}

fn cut(canvas: &mut Canvas, x: f32, y: f32, width: f32) {
    canvas.put(format_args!(
        r##"<path d="M{x} {y}h{width}" stroke="#{:06x}" stroke-width="4" stroke-dasharray="12 8"/>"##,
        mix(SHEET, INK, 0.35)
    ));
}

/// Nothing a scanner could read.
fn barcode(canvas: &mut Canvas, place: Area) {
    let mut x = 0.;
    for bar in 0.. {
        let width = [3., 6., 3., 9., 4., 3., 6.][(bar * 5 + bar / 4) % 7];
        if x + width > place.width {
            break;
        }
        canvas.rect(area(place.x + x, place.y, width, place.height), 0., INK);
        x += width + [4., 3., 6., 4.][bar * 3 % 4];
    }
}

impl Artist<'_> {
    /// What stands on top of a form: the app on the left, `right` across.
    fn letterhead(&self, canvas: &mut Canvas, place: Area, right: &str) {
        let ends = place.x + place.width;
        canvas.mark(area(place.x, place.y, 40., 40.), INK);
        canvas.write(line(&self.name, (place.x + 52., place.y + 31.), 32., INK));
        let right = line(right, (ends, place.y + 30.), LABEL, INK);
        canvas.write(right.mono().ended().within(place.width / 2. - 40.));
    }

    /// The reader's own pass.
    pub(super) fn pass(&self) -> Poster {
        let w = &self.words.0;
        let mut canvas = self.canvas(CITRON);
        let [title, holder] = [text::pass_title(w), text::pass_holder(w)];
        let year = format!("{:04}", self.told.year);
        canvas.turned(-3., (540., 110.), |canvas| {
            canvas.rect(area(486., -40., 108., 300.), 0., INK);
            canvas.mark(area(514., 84., 52., 52.), CITRON);
        });
        canvas.turned(-3., (540., 720.), |canvas| {
            sheet(canvas, area(184., 200., 712., 1050.), 52.);
            canvas.rect(area(460., 230., 160., 28.), 14., CITRON);
            canvas.mark(area(228., 290., 40., 40.), INK);
            canvas.write(line("Zuse", (280., 321.), 34., INK));
            let label = title.to_uppercase();
            canvas.write(
                line(&label, (852., 320.), LABEL, INK)
                    .mono()
                    .ended()
                    .within(420.),
            );
            let photo = area(228., 356., 624., 492.);
            canvas.clipped(photo, 28., |canvas| {
                canvas.rect(photo, 0., CITRON);
                canvas.shade(photo, 6., INK, |_, y| 0.8 * ramp(y, 80., 500.));
                let at = (540., 628.);
                canvas.mascot((self.style.mascot, VIOLET), stance(Act::Idle, at, 500.));
            });
            canvas.write(line(&year, (219., 1018.), 184., INK));
            canvas.write(line(&holder, (228., 1082.), 42., INK).within(624.));
            barcode(canvas, area(228., 1128., 380., 72.));
            canvas.write(line(website(), (852., 1196.), LABEL, INK).mono().ended());
        });
        Poster {
            name: "pass",
            alt: format!("{title} {year}. {holder}"),
            canvas,
        }
    }

    /// How the agents did.
    pub(super) fn review(&self) -> Poster {
        let (words, told) = (self.words, self.told);
        let w = &words.0;
        let (turns, chats, days) = (told.turns(), told.chats(), told.days().len() as i64);
        let title = text::review_title(w);
        let mut canvas = self.canvas(DESK);
        let place = area(124., 112., 832., 0.);
        canvas.turned(-1.4, (540., 675.), |canvas| {
            sheet(canvas, area(68., 60., 944., 1400.), 10.);
            self.letterhead(canvas, place, website());
            canvas.write(line(&title, (120., 262.), 80., INK).within(832.));
            let whose = text::review_subject(w, told.year.to_string()).to_uppercase();
            canvas.write(line(&whose, (124., 314.), LABEL, INK).mono().within(832.).quiet());
            canvas.rect(area(124., 348., 832., 4.), 0., INK);
            let label = text::review_turns(w).to_uppercase();
            canvas.write(line(&label, (124., 408.), LABEL, INK).mono().within(832.));
            let figure = words.number(turns);
            let size = canvas.fit(&figure, 356., 800.);
            let wide = canvas.width(&figure, size);
            let marked = area(94., 744. - size * 0.42, wide + 100., size * 0.5);
            canvas.turned(-1.5, (540., 650.), |canvas| {
                let ends = marked.width;
                canvas.shade(marked, 6., CITRON, |x, _| 1. - 0.9 * ramp(x, ends * 0.6, ends));
            });
            canvas.write(line(&figure, (124. - size * 0.04, 744.), size, INK));

            rule(canvas, 124., 836., 832.);
            rule(canvas, 124., 1004., 832.);
            for (index, (label, value)) in [
                (text::review_chats(w), words.number(chats)),
                (text::days_worked(w), w.number(days)),
                (text::hours_worked(w), w.number(self.hours() as i64)),
            ]
            .iter()
            .enumerate()
            {
                let x = 124. + index as f32 * 284.;
                if index > 0 {
                    canvas.rect(area(x - 26., 836., 2., 168.), 0., mix(SHEET, INK, 0.18));
                }
                let label = label.to_uppercase();
                canvas.write(line(&label, (x, 892.), LABEL, INK).mono().within(256.));
                canvas.write(line(value, (x, 968.), 68., INK).within(244.));
            }
            for (y, ticked, words) in [
                (1064., true, text::review_exceeds(w)),
                (1126., false, text::review_day_off(w)),
            ] {
                canvas.rect(area(124., y, 42., 42.), 10., INK);
                let inside = if ticked { CITRON } else { SHEET };
                canvas.rect(area(128., y + 4., 34., 34.), 7., inside);
                if ticked {
                    canvas.put(format_args!(
                        r##"<path d="M135 {}l7 7 13-15" fill="none" stroke="#{INK:06x}" stroke-width="5" stroke-linecap="round" stroke-linejoin="round"/>"##,
                        y + 22.
                    ));
                }
                canvas.write(line(&words, (186., y + 33.), 36., INK).within(520.));
            }
        });
        canvas.mascot(("bones", LIME), stance(Act::Done, (884., 1200.), 248.));
        let took = sentence([
            &text::turns_lead(w),
            &words.number(turns),
            &text::turns_unit(w, turns),
            &text::turns_detail(w, chats, words.number(chats), days, w.number(days)),
        ]);
        let hours = text::share_hours(w, self.hours() as i64);
        Poster {
            name: "turns",
            alt: format!("{title}. {took}. {} {hours}", w.number(self.hours() as i64)),
            canvas,
        }
    }

    /// What the tokens would have cost at API prices.
    pub(super) fn expenses(&self) -> Option<Poster> {
        const ROWS: usize = 3;
        let words = self.words;
        let w = &words.0;
        let spent = self.told.spent()?;
        let total = self.told.cost()?;
        let mut rows: Vec<_> = spent
            .cost
            .iter()
            .map(|(m, cost)| (m.clone(), *cost))
            .collect();
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
        if rows.len() > ROWS {
            let rest = rows.drain(ROWS - 1..).map(|(_, cost)| cost).sum();
            rows.push((text::expenses_rest(w), rest));
        }
        let most = rows.iter().map(|row| row.1).fold(0., f64::max);
        let title = text::expenses_title(w);
        let subject = text::expenses_subject(w);
        let detail = if spent.unpriced {
            text::expenses_unpriced(w)
        } else {
            text::expenses_detail(w)
        };
        let figure = words.dollars(total);
        let mut canvas = self.canvas(CITRON);
        canvas.turned(1.1, (540., 675.), |canvas| {
            sheet(canvas, area(80., 68., 920., 1214.), 10.);
            self.letterhead(canvas, area(136., 120., 808., 0.), website());
            canvas.write(line(&title, (132., 266.), 80., INK).within(808.));
            let subject = subject.to_uppercase();
            canvas.write(
                line(&subject, (136., 318.), LABEL, INK)
                    .mono()
                    .within(808.)
                    .quiet(),
            );
            canvas.rect(area(136., 352., 808., 4.), 0., INK);
            for (index, (model, cost)) in rows.iter().enumerate() {
                let y = 356. + index as f32 * 138.;
                canvas.write(line(model, (136., y + 58.), 38., INK).within(560.));
                let cost_text = words.dollars(*cost);
                canvas.write(line(&cost_text, (944., y + 58.), 38., INK).ended());
                let length = ((*cost / most * 134.).ceil() as f32 * 6.).max(6.);
                canvas.shade(area(136., y + 80., length, 30.), 6., INK, |x, _| {
                    1. - 0.7 * ramp(x / length, 0.2, 1.)
                });
                rule(canvas, 136., y + 134., 808.);
            }
            canvas.write(line(&figure, (124., 1080.), 280., INK).within(808.));
            for (index, words) in canvas.wrapped(&detail, 34., 808.).iter().enumerate() {
                let y = 1170. + index as f32 * 46.;
                canvas.write(line(words, (136., y), 34., INK).within(808.).quiet());
            }
        });
        Some(Poster {
            name: "expenses",
            alt: format!("{title}. {subject}: {figure}. {detail}"),
            canvas,
        })
    }

    /// Turns started in each hour of the day.
    pub(super) fn time_card(&self) -> Option<Poster> {
        let words = self.words;
        let busiest = self.told.busiest_hour()?;
        let hours = self.told.hours();
        let most = hours[busiest];
        let lead = text::time_of_day_lead(&words.0);
        let (hour, share) = (words.hour(busiest), self.share_of_turns(most));
        let mut canvas = self.canvas(INK);
        canvas.turned(-1.2, (540., 675.), |canvas| {
            canvas.rect(area(88., 68., 904., 1214.), 28., SHEET);
            let card = text::time_card(&words.0).to_uppercase();
            self.letterhead(canvas, area(140., 116., 800., 0.), &card);
            canvas.write(line(&lead, (140., 228.), 40., INK).within(800.));
            canvas.write(line(&hour, (132., 396.), 188., INK).within(500.));
            let share = share.to_uppercase();
            canvas.write(
                line(&share, (940., 396.), LABEL, INK)
                    .mono()
                    .ended()
                    .within(300.),
            );
            for (index, turns) in hours.iter().enumerate() {
                let x = 140. + (index / 12) as f32 * 416.;
                let y = 444. + (index % 12) as f32 * 66.;
                if index == busiest {
                    canvas.rect(area(x, y, 384., 66.), 0., CITRON);
                }
                rule(canvas, x, y, 384.);
                let label = words.hour(index);
                canvas.write(line(&label, (x + 12., y + 43.), LABEL, INK).mono());
                let reach = *turns as f32 / most.max(1) as f32;
                let length = (reach * 40.).ceil() * 6.;
                canvas.shade(area(x + 126., y + 18., length, 30.), 6., INK, |_, _| {
                    0.3 + 0.7 * reach
                });
            }
        });
        Some(Poster {
            name: "busiest-hour",
            alt: format!("{lead} {hour}, {share}"),
            canvas,
        })
    }

    /// Every day of the year, darker with more turns.
    pub(super) fn attendance(&self) -> Option<Poster> {
        let (words, told) = (self.words, self.told);
        let w = &words.0;
        let (busiest, _) = told.busiest_day()?;
        let days = told.days();
        let figure = w.number(days.len() as i64);
        let unit = text::attendance_unit(w, days.len() as i64);
        let streak = told.streak().map(|streak| {
            let days = text::share_days(w, streak, words.number(streak));
            text::attendance_streak(w, days)
        });
        let marked = text::attendance_busiest(w, words.day(busiest));
        let mut canvas = self.canvas(DESK);
        sheet(&mut canvas, area(56., 52., 968., 1246.), 10.);
        let title = text::attendance_title(w);
        self.letterhead(
            &mut canvas,
            area(108., 100., 864., 0.),
            &title.to_uppercase(),
        );
        let size = canvas.fit(&figure, 216., 360.);
        canvas.write(line(&figure, (108. - size * 0.04, 352.), size, INK));
        let said: Vec<&String> = [Some(&unit), streak.as_ref(), Some(&marked)]
            .into_iter()
            .flatten()
            .collect();
        for (index, words) in said.iter().rev().enumerate() {
            let y = 352. - index as f32 * 48.;
            canvas.write(line(words, (972., y), 34., INK).ended().within(460.));
        }

        let mut counts: Vec<_> = days.values().map(|day| day.turns).collect();
        counts.sort_unstable();
        for month in 1..=12 {
            let first = NaiveDate::from_ymd_opt(told.year, month, 1)?;
            let left = 108. + ((month - 1) % 3) as f32 * 306.;
            let top = 424. + ((month - 1) / 3) as f32 * 216.;
            let name = words.month(first).to_uppercase();
            canvas.write(line(&name, (left, top), 24., INK).mono().within(252.));
            let before = first.weekday().num_days_from_monday();
            for date in first.iter_days().take_while(|date| date.month() == month) {
                let cell = before + date.day0();
                let x = left + (cell % 7) as f32 * 36.;
                let y = top + 16. + (cell / 7) as f32 * 27.;
                let place = area(x, y, 28., 20.);
                match days.get(&date) {
                    _ if date == busiest => {
                        canvas.rect(area(x - 7., y - 7., 42., 34.), 9., INK);
                        canvas.rect(area(x - 1., y - 1., 30., 22.), 4., CITRON);
                    }
                    Some(day) => {
                        // By rank: one huge day does not make the others pale.
                        let rank = counts.partition_point(|count| *count < day.turns);
                        let share = rank as f32 / counts.len() as f32;
                        canvas.shade(place, 4., INK, |_, _| 0.3 + 0.7 * share);
                    }
                    None => canvas.rect(area(x + 12., y + 8., 4., 4.), 0., mix(SHEET, INK, 0.4)),
                }
            }
        }
        let said: Vec<&str> = said.into_iter().map(String::as_str).collect();
        Some(Poster {
            name: "attendance",
            alt: format!("{title}. {figure} {}", said.join(". ")),
            canvas,
        })
    }

    /// The agent style, sealed and signed.
    pub(super) fn certificate(&self) -> Poster {
        const SEAL: (f32, f32) = (540., 968.);
        const SIGNATURE: &str = "M6 38C18 10 30 4 30 16S14 44 24 40 44 18 48 22s-10 18-2 16 14-16 18-14-6 14 2 13 12-22 20-30 6 10-2 22-4 12 4 6 14-14 18-10-4 12 4 10 18-8 28-12";
        let lead = text::certificate_lead(&self.words.0);
        let Style { title, reason, .. } = &self.style;
        let mut canvas = self.canvas(INK);
        canvas.rect(area(56., 56., 968., 1238.), 10., SHEET);
        for (inset, width) in [(30., 4.), (44., 2.)] {
            canvas.put(format_args!(
                r##"<rect x="{}" y="{}" width="{}" height="{}" fill="none" stroke="#{INK:06x}" stroke-width="{width}"/>"##,
                56. + inset,
                56. + inset,
                968. - 2. * inset,
                1238. - 2. * inset,
            ));
        }
        canvas.shade(
            area(120., 690., 840., 546.),
            6.,
            mix(DESK, CITRON, 0.35),
            |x, y| {
                // It fades before it reaches the words above it.
                let clear = ramp(y, 40., 130.);
                0.95 * clear * (1. - ramp((x - 420.).hypot(y - 278.), 160., 330.))
            },
        );
        let middle = WIDTH / 2.;
        let label = lead.to_uppercase();
        let half = canvas.width(&self.name, 34.) / 2.;
        canvas.mark(area(middle - half - 26., 150., 40., 40.), INK);
        canvas.write(line(&self.name, (middle + 26., 182.), 34., INK).centered());
        canvas.write(
            line(&label, (middle, 254.), LABEL, INK)
                .mono()
                .centered()
                .within(800.)
                .quiet(),
        );
        let named = halves(title);
        let size = named.iter().map(|part| canvas.fit(part, 176., 820.));
        let size = size.fold(176., f32::min);
        let high = size * 0.94;
        let first = 508. - high * (named.len() - 1) as f32 / 2.;
        for (index, part) in named.iter().enumerate() {
            let y = first + index as f32 * high;
            canvas.write(line(part, (middle, y), size, INK).centered().within(820.));
        }
        for (index, part) in canvas.wrapped(reason, 36., 620.).iter().enumerate() {
            let y = 672. + index as f32 * 46.;
            canvas.write(line(part, (middle, y), 36., INK).centered().within(700.));
        }
        let mut teeth = String::new();
        for tooth in 0..72 {
            let angle = (tooth as f32 * 5.).to_radians();
            let reach = if tooth % 2 == 0 { 210. } else { 192. };
            let (x, y) = (SEAL.0 + reach * angle.cos(), SEAL.1 + reach * angle.sin());
            teeth += &format!("{}{x:.1} {y:.1}", if tooth == 0 { 'M' } else { 'L' });
        }
        canvas.path(&teeth, CITRON);
        canvas.put(format_args!(
            r##"<circle cx="{}" cy="{}" r="164" fill="none" stroke="#{INK:06x}" stroke-width="3"/><path transform="translate(136 1112) scale(2)" d="{SIGNATURE}" fill="none" stroke="#{INK:06x}" stroke-width="2.4" stroke-linecap="round"/>"##,
            SEAL.0, SEAL.1,
        ));
        canvas.mascot((self.style.mascot, VIOLET), stance(Act::Done, SEAL, 300.));
        canvas.write(line(website(), (944., 1204.), LABEL, INK).mono().ended());
        Poster {
            name: "agent-style",
            alt: format!("{lead}: {title}. {reason}"),
            canvas,
        }
    }

    /// Everything at once, for those who post one card. It shows no money.
    pub(super) fn receipt(&self) -> Poster {
        const STEP: f32 = 56.;
        const MOST: usize = 8;
        let (words, told) = (self.words, self.told);
        let w = &words.0;
        let days = |count: u32| text::share_days(w, count, words.number(count));
        let turns = (text::receipt_turns(w), words.number(told.turns()));
        let hours = (text::hours_worked(w), w.number(self.hours() as i64));
        // The hours are the total unless there are none to show.
        let (total, first) = match self.hours() {
            0 => (turns, None),
            _ => (hours, Some(turns)),
        };
        let rows: Vec<(String, String)> = [
            first,
            told.spent().map(|spent| {
                (
                    text::tokens_unit(w),
                    words.tokens(spent.tokens.iter().sum()),
                )
            }),
            told.pull_requests()
                .map(|made| (text::receipt_pull_requests(w), words.number(made.opened))),
            Some((text::days_worked(w), w.number(told.days().len() as i64))),
            told.streak()
                .map(|streak| (text::share_streak(w), days(streak))),
            told.longest()
                .map(|ms| (text::receipt_longest_turn(w), words.duration(ms))),
            told.models()
                .first()
                .map(|(model, _)| (text::share_model(w), (*model).clone())),
            Some((text::share_style(w), self.style.title.clone())),
        ]
        .into_iter()
        .flatten()
        .collect();

        let mut canvas = self.canvas(CITRON);
        canvas.shade(area(0., 0., WIDTH, HEIGHT + 2.), 8., INK, |_, y| {
            0.62 * ramp(y, 500., 1440.)
        });
        // A shorter one hangs lower.
        let top = 150. + (MOST - rows.len()) as f32 * STEP;
        canvas.rect(area(144., top, 792., HEIGHT), 0., SHEET);
        let middle = WIDTH / 2.;
        canvas.mark(area(middle - 78., top + 58., 50., 50.), INK);
        canvas.write(line("Zuse", (middle - 16., top + 98.), 46., INK));
        let name = text::title(w, told.year.to_string());
        let label = name.to_uppercase();
        canvas.write(
            line(&label, (middle, top + 152.), LABEL, INK)
                .mono()
                .centered(),
        );
        cut(&mut canvas, 200., top + 188., 680.);
        for (index, (label, value)) in rows.iter().enumerate() {
            let y = top + 248. + index as f32 * STEP;
            let [label, value] = [label, value].map(|words| words.to_uppercase());
            canvas.write(line(&label, (200., y), 30., INK).mono().within(330.));
            canvas.write(
                line(&value, (880., y), 30., INK)
                    .mono()
                    .ended()
                    .within(320.),
            );
        }
        let below = top + 248. + (rows.len() - 1) as f32 * STEP + 40.;
        cut(&mut canvas, 200., below, 680.);
        canvas.write(line(&total.0, (200., below + 204.), 48., INK).within(236.));
        canvas.write(
            line(&total.1, (884., below + 210.), 232., INK)
                .ended()
                .within(400.),
        );
        cut(&mut canvas, 200., below + 252., 680.);
        barcode(&mut canvas, area(200., below + 284., 420., 76.));
        canvas.write(
            line(website(), (880., below + 356.), LABEL, INK)
                .mono()
                .ended(),
        );
        canvas.mascot(
            ("viking", VIOLET),
            stance(Act::Resting, (836., top - 42.), 256.),
        );
        let mut alt = vec![name, format!("{}: {}", total.0, total.1)];
        alt.extend(
            rows.iter()
                .map(|(label, value)| format!("{label}: {value}")),
        );
        Poster {
            name: "summary",
            alt: alt.join(". "),
            canvas,
        }
    }
}

/// A title of several words in two lines, as even as they get.
fn halves(title: &str) -> Vec<&str> {
    let middle = title.len() / 2;
    let space = title
        .match_indices(' ')
        .min_by_key(|(at, _)| at.abs_diff(middle));
    match space {
        Some((at, _)) => vec![&title[..at], &title[at + 1..]],
        None => vec![title],
    }
}
