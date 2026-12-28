//! The posters: one idea each, drawn from the year's own numbers, with the
//! Interns in it.
//!
//! None has a place for a project, a computer, a path or a price.
use crate::{
    canvas::*,
    style::Style,
    told::{HOUR_MS, Told},
    words::Words,
};
use chrono::{Datelike, NaiveDate};
use std::fmt::Write as _;
use zuse_i18n::messages::wrapped as text;
use zuse_protocol::{
    interns::InternAvatar,
    presentation::intern_mascots::Act,
    wrapped::{InternFace, PullRequests},
};

const CITRON: Color = 0xe6f451;
const INK: Color = 0x10110c;
const PAPER: Color = 0xf4f3ec;
const WHITE: Color = 0xffffff;
const VIOLET: Color = 0x743fe5;
const CORAL: Color = 0xff4b3e;
const TEAL: Color = 0x00c9bd;
const BLUE: Color = 0x1687ff;
const ORANGE: Color = 0xff7a1a;
const PINK: Color = 0xff5fa8;
const YELLOW: Color = 0xffc400;
const GREEN: Color = 0x00c853;
const NIGHT: Color = 0x0f1020;
const INDIGO: Color = 0x4a35c8;

const LEAD: f32 = 214.;
/// A line about the figure, and the smaller labels.
const DETAIL: f32 = 38.;
const LABEL: f32 = 32.;

/// A finished drawing.
pub struct Poster {
    pub name: &'static str,
    /// The colour that goes around it on screen.
    pub tint: Color,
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
        canvas.write(line(&self.lead, (MARGIN, LEAD), 50., ink).within(ACROSS));
        // The first letter's own margin grows with it.
        canvas.write(line(&self.figure, (MARGIN - size * 0.04, figure), size, ink).within(ACROSS));
        let below = if self.unit.is_empty() { 0. } else { 100. };
        canvas.write(line(&self.unit, (MARGIN, figure + below), 72., ink).within(ACROSS));
        canvas.write(
            line(&self.detail, (MARGIN, figure + below + 62.), DETAIL, ink)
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

/// The house's own, for those without Interns.
const HOUSE: [(&str, &str); 3] = [("hex", "teal"), ("ace", "coral"), ("bones", "violet")];

pub struct Artist<'a> {
    pub words: &'a Words,
    pub told: &'a Told,
    pub style: Style,
    /// The app and the year, on top of every poster.
    pub name: String,
}

impl Artist<'_> {
    /// Every poster there is enough behind, in the order they are told.
    pub fn posters(&self) -> Vec<Poster> {
        [
            Some(self.opening()),
            Some(self.turns()),
            self.time(),
            self.models(),
            self.busiest_day(),
            self.time_of_day(),
            self.longest_turn(),
            self.streak(),
            self.pull_requests(),
            self.interns(),
            Some(self.agent_style()),
            Some(self.summary()),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn sheet(&self, ground: Color, ink: Color) -> Canvas {
        Canvas::new(self.words.0.locale(), &self.name, ground, ink)
    }

    /// Up to three faces: the user's own Interns first.
    fn cast(&self) -> Vec<InternFace> {
        let own = self.told.interns().map(|interns| interns.faces);
        let own = own.into_iter().flatten().map(|(face, _)| face);
        let house = HOUSE.map(|(mascot, color)| InternFace {
            name: String::new(),
            avatar: InternAvatar {
                mascot: mascot.into(),
                color: color.into(),
            },
            image: None,
        });
        own.chain(house).take(3).collect()
    }

    fn opening(&self) -> Poster {
        let mut canvas = self.sheet(CITRON, INK);
        let lead = text::opening_lead(&self.words.0);
        canvas.write(line(&lead, (MARGIN, 200.), 50., INK).within(ACROSS));
        let year = format!("{:04}", self.told.year);
        let (century, rest) = year.split_at(year.len() - 2);
        for (digits, baseline) in [(century, 768.), (rest, 1310.)] {
            canvas.write(line(digits, (MARGIN - 42., baseline), 740., INK));
        }
        let stances = [
            stance(Act::Idle, (560., 790.), 330.).leaning(-8.),
            stance(Act::Done, (190., 830.), 230.).leaning(6.),
            stance(Act::Replying, (915., 1130.), 400.).leaning(8.),
        ];
        for (face, stance) in self.cast().iter().zip(stances) {
            canvas.intern(face, stance);
        }
        Poster {
            name: "year",
            tint: TEAL,
            alt: sentence([&lead, &year]),
            canvas,
        }
    }

    /// One square for each turn, or for ten, a hundred or more of them.
    fn turns(&self) -> Poster {
        const ROOM: f32 = 600.;
        const MOST: u32 = 4000;
        let (w, told) = (&self.words.0, self.told);
        let turns = told.turns();
        let mut each = 1;
        while turns.div_ceil(each) > MOST {
            each *= 10;
        }
        let squares = turns.div_ceil(each);
        let mut columns = (squares as f32 * WIDTH / ROOM).sqrt().ceil() as u32;
        while squares.div_ceil(columns) as f32 * WIDTH / columns as f32 > ROOM {
            columns += 1;
        }
        let step = WIDTH / columns as f32;
        let rows = squares.div_ceil(columns);
        let top = HEIGHT - rows as f32 * step;

        let mut canvas = self.sheet(VIOLET, WHITE);
        canvas.mascot(
            ("rogue", "pink"),
            stance(Act::Idle, (WIDTH - 210., top - 40.), 290.).leaning(5.),
        );
        // It stands behind the pile, not in the gaps between the squares.
        canvas.rect(area(0., top + step, WIDTH, HEIGHT - top - step), 0., VIOLET);
        let highest = squares - (rows - 1) * columns;
        canvas.rect(area(0., top, highest as f32 * step, step), 0., VIOLET);
        let (side, air) = (step * 0.86, step * 0.07);
        let mut pile = String::new();
        for square in 0..squares {
            let x = (square % columns) as f32 * step + air;
            let y = HEIGHT - (square / columns + 1) as f32 * step + air;
            let _ = write!(pile, "M{x:.1} {y:.1}h{side:.1}v{side:.1}h-{side:.1}z");
        }
        canvas.path(&pile, CITRON);
        let key = text::turns_key(w, each, self.words.number(each));
        canvas.write(line(&key, (MARGIN, top - 28.), LABEL, WHITE).within(620.));

        let days = told.days().len() as i64;
        let head = Head {
            lead: text::turns_lead(w),
            figure: self.words.number(turns),
            unit: text::turns_unit(w, turns),
            detail: text::turns_detail(
                w,
                told.chats(),
                self.words.number(told.chats()),
                days,
                w.number(days),
            ),
        };
        head.draw(&mut canvas, WHITE, 330.);
        Poster {
            name: "turns",
            tint: VIOLET,
            alt: head.in_words(),
            canvas,
        }
    }

    /// The hours laid end to end, a bar for each day and night of them.
    fn time(&self) -> Option<Poster> {
        const SKY: &str = r##"<linearGradient id="sky" gradientUnits="userSpaceOnUse" x1="72" x2="1008" y1="0" y2="0"><stop offset="0" stop-color="#2a1a78"/><stop offset=".22" stop-color="#743fe5"/><stop offset=".33" stop-color="#ff5fa8"/><stop offset=".45" stop-color="#ffc400"/><stop offset=".55" stop-color="#e6f451"/><stop offset=".7" stop-color="#ff7a1a"/><stop offset=".82" stop-color="#ff4b8a"/><stop offset="1" stop-color="#2a1a78"/></linearGradient>"##;
        const ROOM: f32 = 550.;
        let w = &self.words.0;
        let hours = self.told.worked_ms() / HOUR_MS;
        if hours == 0 {
            return None;
        }
        let days = hours / 24;
        let bars = hours.div_ceil(24);
        let step = (ROOM / bars as f32).min(150.);
        let gap = (step * 0.18).min(12.);
        let top = HEIGHT - MARGIN + gap - bars as f32 * step;
        let mut canvas = self.sheet(NIGHT, WHITE);
        canvas.put(format_args!("<defs>{SKY}</defs>"));
        let last = (hours - (bars - 1) * 24) as f32 / 24.;
        for bar in 0..bars {
            let y = top + bar as f32 * step;
            let part = if bar + 1 == bars { last } else { 1. };
            let day = area(MARGIN, y, ACROSS, step - gap);
            canvas.rect(day, day.height / 2., mix(NIGHT, WHITE, 0.1));
            let shown = area(MARGIN, y, ACROSS * part, day.height);
            canvas.clipped(shown, 0., |canvas| {
                canvas.put(format_args!(
                    r#"<rect x="{MARGIN}" y="{y}" width="{ACROSS}" height="{0}" rx="{1}" fill="url(#sky)"/>"#,
                    day.height,
                    day.height / 2.
                ));
            });
        }
        // Asleep in what is left of the last day, or on top of it all.
        let bed = if last < 0.7 {
            (MARGIN + ACROSS * last + 130., HEIGHT - 118.)
        } else {
            (WIDTH - 230., top - 70.)
        };
        canvas.mascot(
            ("napper", "teal"),
            stance(Act::Resting, bed, 210.).leaning(4.),
        );
        let head = Head {
            lead: text::time_lead(w),
            figure: w.number(hours as i64),
            unit: text::time_unit(w, hours as i64),
            detail: if days >= 2 {
                text::time_days(w, w.number(days as i64))
            } else {
                String::new()
            },
        };
        head.draw(&mut canvas, WHITE, 330.);
        Some(Poster {
            name: "hours",
            tint: INDIGO,
            alt: head.in_words(),
            canvas,
        })
    }

    /// The three most used, on a podium.
    fn models(&self) -> Option<Poster> {
        const STEP: f32 = 304.;
        const GAP: f32 = 12.;
        const CLIMBERS: [((&str, &str), Act); 3] = [
            (("bolt", "coral"), Act::Done),
            (("goggles", "blue"), Act::Idle),
            (("giggles", "green"), Act::Idle),
        ];
        let words = self.words;
        let models = self.told.models();
        let (favourite, most) = *models.first()?;
        let places = models.len().min(3);
        let order: &[usize] = match places {
            1 => &[0],
            2 => &[1, 0],
            _ => &[1, 0, 2],
        };
        let mut canvas = self.sheet(PINK, INK);
        let mut alt = Vec::new();
        let left = (WIDTH - places as f32 * (STEP + GAP) + GAP) / 2.;
        for (column, place) in order.iter().enumerate() {
            let (model, turns) = models[*place];
            let (mascot, act) = CLIMBERS[*place];
            let height = 170. + 390. * turns as f32 / most.max(1) as f32;
            let (x, y) = (left + column as f32 * (STEP + GAP), HEIGHT - height);
            canvas.mascot(mascot, stance(act, (x + STEP / 2., y - 92.), 236.));
            let step = if *place == 0 { CITRON } else { PAPER };
            canvas.rect(area(x, y, STEP, height + 40.), 28., step);
            let share = format!("{}%", words.percent(self.told.share(turns)));
            canvas.write(line(
                &(place + 1).to_string(),
                (x + 28., y + 130.),
                128.,
                INK,
            ));
            canvas.write(line(&share, (x + STEP - 28., y + 66.), 44., INK).ended());
            canvas.write(line(model, (x + 28., HEIGHT - 34.), LABEL, INK).within(STEP - 56.));
        }
        for (model, turns) in models.iter().take(places) {
            let share = words.percent(self.told.share(*turns));
            alt.push(format!("{model} {share}%"));
        }
        let agents = self.told.agents();
        let head = Head {
            lead: text::models_lead(&words.0),
            figure: favourite.clone(),
            detail: agents
                .first()
                .map(|(agent, turns)| {
                    let share = words.percent(self.told.share(*turns));
                    text::models_detail(&words.0, (*agent).clone(), share)
                })
                .unwrap_or_default(),
            ..Head::default()
        };
        head.draw(&mut canvas, INK, 200.);
        Some(Poster {
            name: "models",
            tint: PINK,
            alt: format!("{}. {}", head.in_words(), alt.join(", ")),
            canvas,
        })
    }

    /// A page torn from the calendar over the whole year, day by day.
    fn busiest_day(&self) -> Option<Poster> {
        let (date, day) = self.told.busiest_day()?;
        let words = self.words;
        let mut canvas = self.sheet(ORANGE, INK);
        self.calendar(&mut canvas, date)?;
        let lead = text::busiest_day_lead(&words.0);
        canvas.write(line(&lead, (MARGIN, LEAD), 50., INK).within(ACROSS));
        canvas.turned(-4., (540., 620.), |canvas| {
            let page = area(200., 286., 660., 650.);
            canvas.rect(area(210., 300., 660., 650.), 48., mix(ORANGE, 0, 0.19));
            canvas.rect(page, 48., PAPER);
            canvas.clipped(page, 48., |canvas| {
                canvas.rect(area(200., 286., 660., 144.), 0., CORAL);
            });
            let month = words.month(date);
            canvas.write(
                line(&month, (530., 382.), 64., WHITE)
                    .centered()
                    .within(560.),
            );
            canvas.write(line(&date.day().to_string(), (512., 850.), 500., INK).centered());
        });
        canvas.mascot(
            ("jitter", "blue"),
            stance(Act::Idle, (890., 880.), 300.).leaning(8.),
        );
        let detail = text::busiest_day_detail(
            &words.0,
            words.duration(day.worked_ms),
            day.turns,
            words.number(day.turns),
        );
        canvas.write(line(&detail, (MARGIN, 1086.), DETAIL, INK).within(ACROSS));
        Some(Poster {
            name: "busiest-day",
            tint: ORANGE,
            alt: sentence([&lead, &words.day(date), &detail]),
            canvas,
        })
    }

    /// Every day of the year, darker with more turns, `marked` picked out.
    fn calendar(&self, canvas: &mut Canvas, marked: NaiveDate) -> Option<()> {
        const TOP: f32 = 1140.;
        let days = self.told.days();
        let mut counts: Vec<_> = days.values().map(|day| day.turns).collect();
        counts.sort_unstable();
        let first = NaiveDate::from_ymd_opt(self.told.year, 1, 1)?;
        let before = first.weekday().num_days_from_monday();
        let length = if first.leap_year() { 366 } else { 365 };
        let side = ACROSS / (before + length).div_ceil(7) as f32;
        let square = |date: NaiveDate| {
            let cell = before + date.ordinal0();
            let x = MARGIN + (cell / 7) as f32 * side;
            (x, TOP + (cell % 7) as f32 * side, side - 3.)
        };
        // By rank, so that one huge day does not make every other one pale.
        let mut shades = [const { String::new() }; 4];
        for date in first.iter_days().take(length as usize) {
            let turns = days.get(&date).map_or(0, |day| day.turns);
            let shade = match turns {
                0 => 0,
                _ => 1 + counts.partition_point(|count| *count < turns) * 3 / counts.len(),
            };
            let (x, y, side) = square(date);
            let _ = write!(
                shades[shade],
                "M{x:.1} {y:.1}h{side:.1}v{side:.1}h-{side:.1}z"
            );
        }
        for (shade, share) in shades.iter().zip([0.14, 0.4, 0.7, 1.]) {
            canvas.path(shade, mix(ORANGE, INK, share));
        }
        let (x, y, side) = square(marked);
        for (grow, color) in [(7., INK), (3., CITRON)] {
            let all = side + 2. * grow;
            canvas.rect(area(x - grow, y - grow, all, all), 5., color);
        }
        Some(())
    }

    /// The day as a clock, a wedge for each hour.
    fn time_of_day(&self) -> Option<Poster> {
        const INSIDE: f32 = 220.;
        const OUTSIDE: f32 = 486.;
        const MIDDLE: (f32, f32) = (540., 750.);
        let words = self.words;
        let busiest = self.told.busiest_hour()?;
        let hours = self.told.hours();
        let most = hours[busiest];
        let mut canvas = self.sheet(BLUE, WHITE);
        let point = |radius: f32, degrees: f32| {
            let angle = (degrees - 90.).to_radians();
            let (x, y) = (radius * angle.cos(), radius * angle.sin());
            format!("{:.1} {:.1}", MIDDLE.0 + x, MIDDLE.1 + y)
        };
        for (hour, turns) in hours.iter().enumerate() {
            let (from, to) = (hour as f32 * 15. + 1.2, (hour + 1) as f32 * 15. - 1.2);
            let share = *turns as f32 / most.max(1) as f32;
            let reach = INSIDE + 26. + (OUTSIDE - INSIDE - 26.) * share;
            let color = match *turns {
                0 => mix(BLUE, WHITE, 0.28),
                _ if hour == busiest => CITRON,
                _ => WHITE,
            };
            canvas.path(
                &format!(
                    "M{}L{}A{reach} {reach} 0 0 1 {}L{}A{INSIDE} {INSIDE} 0 0 0 {}z",
                    point(INSIDE, from),
                    point(reach, from),
                    point(reach, to),
                    point(INSIDE, to),
                    point(INSIDE, from),
                ),
                color,
            );
        }
        let lead = text::time_of_day_lead(&words.0);
        let hour = words.hour(busiest);
        let share = words.percent(self.told.share(most));
        let detail = text::time_of_day_detail(&words.0, share);
        canvas.write(line(&lead, (MARGIN, LEAD), 50., WHITE).within(ACROSS));
        canvas.write(
            line(&hour, (MIDDLE.0, MIDDLE.1 + 52.), 150., WHITE)
                .centered()
                .within(380.),
        );
        canvas.write(
            line(&detail, (MIDDLE.0, 1290.), DETAIL, WHITE)
                .centered()
                .within(ACROSS),
        );
        Some(Poster {
            name: "busiest-hour",
            tint: BLUE,
            alt: sentence([&lead, &hour, &detail]),
            canvas,
        })
    }

    /// A long road.
    fn longest_turn(&self) -> Option<Poster> {
        const ROAD: &str =
            "M-60 700H930a80 80 0 0 1 0 160H150a80 80 0 0 0 0 160H930a80 80 0 0 1 0 160H520";
        let words = self.words;
        let turn = self.told.longest()?;
        let day = words.day(turn.day);
        let mut canvas = self.sheet(TEAL, INK);
        for (color, width, dashes) in [(INK, 112, "none"), (CITRON, 8, "34 30")] {
            canvas.put(format_args!(
                r##"<path d="{ROAD}" fill="none" stroke="#{color:06x}" stroke-width="{width}" stroke-dasharray="{dashes}" stroke-linecap="round"/>"##
            ));
        }
        canvas.mascot(
            ("ace", "orange"),
            stance(Act::Building, (480., 1140.), 330.).leaning(-6.),
        );
        let head = Head {
            lead: text::longest_lead(&words.0),
            figure: words.duration(turn.worked_ms),
            detail: match &turn.model {
                Some(model) => text::longest_detail(&words.0, day, model.clone()),
                None => day,
            },
            ..Head::default()
        };
        head.draw(&mut canvas, INK, 260.);
        Some(Poster {
            name: "longest-turn",
            tint: TEAL,
            alt: head.in_words(),
            canvas,
        })
    }

    /// A step up for each day.
    fn streak(&self) -> Option<Poster> {
        const TOP: f32 = 920.;
        const LOWEST: f32 = 60.;
        let w = &self.words.0;
        let streak = self.told.streak()?;
        let steps = streak.days as f32;
        // The last one always has room for the one standing on it.
        let last = (WIDTH / steps).max(190.);
        let width = (WIDTH - last) / (steps - 1.);
        let mut canvas = self.sheet(CORAL, INK);
        for step in 0..streak.days - 1 {
            let done = (step + 1) as f32 / steps;
            let height = LOWEST + (HEIGHT - TOP - LOWEST) * done;
            canvas.rect(
                area(step as f32 * width, HEIGHT - height, width + 1., height),
                0.,
                mix(CORAL, INK, 0.25 + 0.75 * done),
            );
        }
        canvas.rect(area(WIDTH - last, TOP, last, HEIGHT - TOP), 0., CITRON);
        let x = (WIDTH - last / 2.).min(WIDTH - 150.);
        canvas.mascot(
            ("champ", "yellow"),
            stance(Act::Done, (x, TOP - 106.), 260.),
        );
        let head = Head {
            lead: text::streak_lead(w),
            figure: self.words.number(streak.days),
            unit: text::streak_unit(w, streak.days),
            detail: text::streak_detail(w, self.words.day(streak.from), self.words.day(streak.to)),
        };
        head.draw(&mut canvas, INK, 330.);
        Some(Poster {
            name: "streak",
            tint: CORAL,
            alt: head.in_words(),
            canvas,
        })
    }

    fn pull_requests(&self) -> Option<Poster> {
        const BAND: f32 = 56.;
        let w = &self.words.0;
        let PullRequests { opened, merged } = self.told.pull_requests()?;
        let mut canvas = self.sheet(PAPER, INK);
        for (band, color) in [CORAL, ORANGE, YELLOW, GREEN, BLUE, VIOLET]
            .into_iter()
            .enumerate()
        {
            let radius = 470. - band as f32 * BAND;
            canvas.put(format_args!(
                r##"<path d="M{} {}V1190a{radius} {radius} 0 0 1 {} 0V{}" fill="none" stroke="#{color:06x}" stroke-width="{}"/>"##,
                WIDTH / 2. - radius,
                HEIGHT + 10.,
                2. * radius,
                HEIGHT + 10.,
                BAND + 0.6,
            ));
        }
        canvas.mascot(
            ("cheeky", "pink"),
            stance(Act::Done, (WIDTH / 2., HEIGHT - 140.), 270.),
        );
        let head = Head {
            lead: text::pull_requests_lead(w),
            figure: self.words.number(opened),
            unit: text::pull_requests_unit(w, opened),
            detail: merged
                .map(|merged| text::pull_requests_detail(w, self.words.number(merged)))
                .unwrap_or_default(),
        };
        head.draw(&mut canvas, INK, 330.);
        Some(Poster {
            name: "pull-requests",
            tint: PAPER,
            alt: head.in_words(),
            canvas,
        })
    }

    /// The line-up, bigger for those who did more.
    fn interns(&self) -> Option<Poster> {
        const MOST: usize = 4;
        const FLOOR: f32 = 1130.;
        let words = self.words;
        let interns = self.told.interns()?;
        let shown = &interns.faces[..interns.faces.len().min(MOST)];
        let busiest = shown.first()?.1.max(1) as f32;
        let mut canvas = self.sheet(YELLOW, INK);
        let width = ACROSS / shown.len() as f32;
        let largest = (width * 1.38).min(430.);
        let mut named = Vec::new();
        for (index, (face, turns)) in shown.iter().enumerate() {
            let x = MARGIN + width * (index as f32 + 0.5);
            let size = largest * (0.66 + 0.34 * *turns as f32 / busiest);
            let act = [Act::Replying, Act::Done, Act::Idle][index % 3];
            canvas.intern(face, stance(act, (x, FLOOR - size * 0.44), size));
            let did = sentence([&words.number(*turns), &text::turns_unit(&words.0, *turns)]);
            canvas.write(
                line(&face.name, (x, 1236.), 48., INK)
                    .centered()
                    .within(width - 20.),
            );
            canvas.write(
                line(&did, (x, 1286.), LABEL, INK)
                    .centered()
                    .within(width - 20.)
                    .quiet(),
            );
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
        head.draw(&mut canvas, INK, 330.);
        Some(Poster {
            name: "interns",
            tint: YELLOW,
            alt: format!("{}. {}", head.in_words(), named.join(", ")),
            canvas,
        })
    }

    fn agent_style(&self) -> Poster {
        const MIDDLE: (f32, f32) = (540., 610.);
        let mut canvas = self.sheet(VIOLET, WHITE);
        let mut rays = String::new();
        for ray in 0..18 {
            let edge = |degrees: i32| {
                let angle = (degrees as f32).to_radians();
                let (x, y) = (1300. * angle.cos(), 1300. * angle.sin());
                format!("{:.1} {:.1}", MIDDLE.0 + x, MIDDLE.1 + y)
            };
            let (from, to) = (edge(ray * 20), edge(ray * 20 + 10));
            let _ = write!(rays, "M{} {}L{from}L{to}z", MIDDLE.0, MIDDLE.1);
        }
        // Under the app's name, which the sheet has already set.
        canvas.clipped(area(0., 130., WIDTH, HEIGHT - 130.), 0., |canvas| {
            canvas.path(&rays, mix(VIOLET, WHITE, 0.1));
        });
        let disc = area(MIDDLE.0 - 330., MIDDLE.1 - 330., 660., 660.);
        canvas.rect(disc, 330., CITRON);
        canvas.mascot(
            self.style.mascot,
            stance(Act::Done, (MIDDLE.0, MIDDLE.1 - 10.), 560.),
        );
        let lead = text::style_lead(&self.words.0);
        let Style { title, reason, .. } = &self.style;
        for (words, y, size) in [
            (&lead, LEAD, 50.),
            (title, 1112., 150.),
            (reason, 1192., DETAIL),
        ] {
            canvas.write(
                line(words, (WIDTH / 2., y), size, WHITE)
                    .centered()
                    .within(ACROSS),
            );
        }
        Poster {
            name: "agent-style",
            tint: VIOLET,
            alt: format!("{lead}: {title}. {reason}"),
            canvas,
        }
    }

    /// Everything at once, for those who post one card.
    fn summary(&self) -> Poster {
        const GAP: f32 = 14.;
        const EDGE: f32 = 40.;
        const ROUND: f32 = 36.;
        const INSET: f32 = 32.;
        let (words, told) = (self.words, self.told);
        let w = &words.0;
        let mut canvas = self.sheet(INK, WHITE);
        let across = WIDTH - 2. * EDGE;
        let hero = area(EDGE, 150., across, 470.);

        let hours = told.worked_ms() / HOUR_MS;
        let turns = (
            words.number(told.turns()),
            text::turns_unit(w, told.turns()),
        );
        // The hours lead unless there are none to show.
        let (first, mut facts) = if hours > 0 {
            let first = (w.number(hours as i64), text::share_hours(w, hours as i64));
            (first, vec![turns])
        } else {
            (turns, Vec::new())
        };
        if let Some(made) = told.pull_requests() {
            let unit = text::pull_requests_unit(w, made.opened);
            facts.push((words.number(made.opened), unit));
        }
        if let Some(streak) = told.streak() {
            let days = text::share_days(w, streak.days, words.number(streak.days));
            facts.push((days, text::share_streak(w)));
        }
        if let Some((model, _)) = told.models().first() {
            facts.push(((*model).clone(), text::share_model(w)));
        }

        canvas.rect(hero, ROUND, CITRON);
        canvas.clipped(hero, ROUND, |canvas| self.skyline(canvas, hero));
        let (figure, unit) = &first;
        canvas.write(line(figure, (EDGE + 22., 354.), 270., INK).within(620.));
        canvas.write(line(unit, (EDGE + 34., 432.), 44., INK).within(620.));
        canvas.mascot(
            self.style.mascot,
            stance(Act::Done, (WIDTH - 200., 310.), 250.).leaning(6.),
        );

        let rows = facts.len().div_ceil(2);
        let top = hero.y + hero.height + GAP;
        let height = (HEIGHT - EDGE - top - rows as f32 * GAP) / (rows + 1) as f32;
        let colors = [(VIOLET, WHITE), (TEAL, INK), (CORAL, INK), (PAPER, INK)];
        for (index, ((value, label), (ground, ink))) in facts.iter().zip(colors).enumerate() {
            let alone = index + 1 == facts.len() && index % 2 == 0;
            let half = (across - GAP) / 2.;
            let width = if alone { across } else { half };
            let x = EDGE + (index % 2) as f32 * (half + GAP);
            let y = top + (index / 2) as f32 * (height + GAP);
            canvas.rect(area(x, y, width, height), ROUND, ground);
            let inside = width - 2. * INSET;
            canvas.write(line(value, (x + INSET, y + 122.), 116., ink).within(inside));
            canvas.write(line(label, (x + INSET, y + height - INSET), LABEL, ink).within(inside));
        }

        let style = area(EDGE, HEIGHT - EDGE - height, across, height);
        let label = text::share_style(w);
        canvas.rect(style, ROUND, BLUE);
        let x = EDGE + INSET;
        canvas.write(line(&self.style.title, (x, style.y + 112.), 84., WHITE).within(540.));
        canvas.write(line(&label, (x, HEIGHT - EDGE - INSET), LABEL, WHITE).within(540.));
        // They may look over the edge, but not hang out below it.
        let stage = area(EDGE, style.y - 60., across, height + 60.);
        canvas.clipped(stage, ROUND, |canvas| {
            for (index, face) in self.cast().iter().take(2).enumerate() {
                let x = WIDTH - 330. + index as f32 * 170.;
                canvas.intern(face, stance(Act::Idle, (x, HEIGHT - 100.), 200.));
            }
        });

        let facts = std::iter::once(&first).chain(&facts);
        let mut alt = vec![self.name.clone()];
        alt.extend(facts.map(|(value, label)| format!("{value} {label}")));
        alt.push(format!("{label}: {}", self.style.title));
        Poster {
            name: "summary",
            tint: BLUE,
            alt: alt.join(". "),
            canvas,
        }
    }

    /// Turns week by week along the bottom of `ground`.
    fn skyline(&self, canvas: &mut Canvas, ground: Area) {
        let mut weeks = [0; 53];
        for (date, day) in self.told.days() {
            weeks[date.ordinal0() as usize / 7] += day.turns;
        }
        let most = weeks.iter().copied().max().unwrap_or(0).max(1);
        let step = ground.width / weeks.len() as f32;
        let mut path = String::new();
        for (week, turns) in weeks.iter().enumerate() {
            let height = (165. * *turns as f32 / most as f32).max(6.);
            let x = ground.x + week as f32 * step + 1.5;
            let y = ground.y + ground.height - height;
            let width = step - 3.;
            let _ = write!(path, "M{x:.1} {y:.1}h{width:.1}v{height:.1}h-{width:.1}z");
        }
        canvas.path(&path, INK);
    }
}
