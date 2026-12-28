//! Several computers' years, told as one story.
use crate::picture::{self, Poster};
use chrono::{Datelike, Days, NaiveDate};
use std::collections::BTreeMap;
use zuse_i18n::{Locale, Localizer, messages::wrapped as text};
use zuse_protocol::wrapped::*;

/// A day or an hour stands out only among this many days.
const ENOUGH_DAYS: usize = 5;
const ENOUGH_STREAK: u32 = 3;
const ENOUGH_PULL_REQUESTS: u32 = 3;
const ENOUGH_INTERN_TURNS: u32 = 5;
const ENOUGH_LONGEST_MS: u64 = 10 * MINUTE_MS;
const MINUTE_MS: u64 = 60_000;
const HOUR_MS: u64 = 60 * MINUTE_MS;
/// A record that starts later than this in January has a beginning to mention.
const FIRST_WEEK: u32 = 7;
const ROWS: usize = 4;

/// Tells `request.years` as one story, leaving out every card there is too
/// little behind.
pub fn tell(request: &StoryRequest) -> Story {
    let locale = request
        .locale
        .as_deref()
        .and_then(Locale::from_language)
        .unwrap_or_default();
    let mut teller = Teller {
        words: Localizer::new(locale),
        year: request.year,
        told: merge(&request.years),
    };
    let mut story = Story {
        title: text::title(&teller.words, request.year.to_string()),
        notes: teller.notes(&request.missing),
        ..Story::default()
    };
    if teller.turns() < ENOUGH_TURNS {
        return story;
    }
    story.cards = teller.cards();
    let locale = if picture::can_write(locale) {
        locale
    } else {
        Locale::En
    };
    teller.words = Localizer::new(locale);
    let poster = teller.poster();
    story.picture_alt = poster.in_words();
    story.picture = picture::png(&poster, locale);
    story
}

fn merge(years: &[Year]) -> Year {
    let mut all = Year::default();
    let mut interns: BTreeMap<&str, InternYear> = BTreeMap::new();
    let mut merged = Some(0);
    for year in years {
        all.chats += year.chats;
        for (date, day) in &year.days {
            let sum = all.days.entry(*date).or_default();
            sum.turns += day.turns;
            sum.worked_ms += day.worked_ms;
        }
        for (sum, hour) in all.hours.iter_mut().zip(year.hours) {
            *sum += hour;
        }
        for (sums, counts) in [
            (&mut all.models, &year.models),
            (&mut all.agents, &year.agents),
        ] {
            for (name, turns) in counts {
                *sums.entry(name.clone()).or_default() += turns;
            }
        }
        let worked = |turn: &Option<LongestTurn>| turn.as_ref().map_or(0, |turn| turn.worked_ms);
        if worked(&year.longest) > worked(&all.longest) {
            all.longest = year.longest.clone();
        }
        all.pull_requests.opened += year.pull_requests.opened;
        if year.pull_requests.opened > 0 {
            merged = merged.zip(year.pull_requests.merged).map(|(a, b)| a + b);
        }
        for intern in &year.interns {
            let sum = interns.entry(&intern.id).or_default();
            sum.turns += intern.turns;
            sum.worked_ms += intern.worked_ms;
            if sum.face.is_none() {
                sum.face = intern.face.clone();
            }
        }
    }
    all.pull_requests.merged = merged;
    all.interns = interns.into_values().collect();
    all.interns
        .sort_by_key(|intern| std::cmp::Reverse(intern.turns));
    all
}

struct Teller {
    words: Localizer,
    year: i32,
    told: Year,
}

struct Streak {
    days: u32,
    from: NaiveDate,
    to: NaiveDate,
}

impl Teller {
    fn cards(&self) -> Vec<Card> {
        [
            self.opening(),
            Some(self.turns_card()),
            self.time(),
            self.models(),
            self.busiest_day(),
            self.time_of_day(),
            self.longest(),
            self.streak_card(),
            self.pull_requests(),
            self.interns(),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn notes(&self, missing: &[String]) -> Vec<String> {
        let w = &self.words;
        let mut notes = Vec::new();
        if let Some((first, _)) = self.span()
            && (first.month(), first.day()) > (1, FIRST_WEEK)
        {
            notes.push(text::note_start(w, self.day(first)));
        }
        if !missing.is_empty() {
            notes.push(text::note_missing(
                w,
                missing.len() as i64,
                missing.join(", "),
            ));
        }
        notes.push(text::note_cloud(w));
        notes
    }

    fn opening(&self) -> Option<Card> {
        let (first, last) = self.span()?;
        Some(Card {
            kind: CardKind::Opening,
            lead: text::opening_lead(&self.words),
            figure: self.year.to_string(),
            detail: text::opening_detail(&self.words, self.day(first), self.day(last)),
            ..Card::default()
        })
    }

    fn turns_card(&self) -> Card {
        let w = &self.words;
        let (turns, chats) = (self.turns(), self.told.chats);
        let days = self.told.days.len() as i64;
        Card {
            kind: CardKind::Turns,
            lead: text::turns_lead(w),
            figure: self.number(turns),
            unit: text::turns_unit(w, turns),
            detail: text::turns_detail(w, chats, self.number(chats), days, w.number(days)),
            chart: None,
        }
    }

    fn time(&self) -> Option<Card> {
        let w = &self.words;
        let hours = self.worked_ms() / HOUR_MS;
        (hours > 0).then(|| Card {
            kind: CardKind::Time,
            lead: text::time_lead(w),
            figure: w.number(hours as i64),
            unit: text::time_unit(w, hours as i64),
            detail: text::time_detail(w),
            chart: None,
        })
    }

    fn models(&self) -> Option<Card> {
        let models = ranked(&self.told.models);
        let (favourite, _) = models.first()?;
        let detail = ranked(&self.told.agents)
            .first()
            .map(|(agent, turns)| {
                text::models_detail(&self.words, (*agent).clone(), self.percent(*turns))
            })
            .unwrap_or_default();
        Some(Card {
            kind: CardKind::Models,
            lead: text::models_lead(&self.words),
            figure: (*favourite).clone(),
            detail,
            chart: Some(Chart::Ranking {
                rows: models
                    .iter()
                    .take(ROWS)
                    .map(|(model, turns)| Rank {
                        label: (*model).clone(),
                        value: format!("{}%", self.percent(*turns)),
                        share: *turns as f32 / self.turns() as f32,
                    })
                    .collect(),
            }),
            ..Card::default()
        })
    }

    fn busiest_day(&self) -> Option<Card> {
        if self.told.days.len() < ENOUGH_DAYS {
            return None;
        }
        // The earlier of two equal days.
        let (date, day) = self
            .told
            .days
            .iter()
            .rev()
            .max_by_key(|(_, day)| (day.turns, day.worked_ms))?;
        let (_, last) = self.span()?;
        Some(Card {
            kind: CardKind::BusiestDay,
            lead: text::busiest_day_lead(&self.words),
            figure: self.day(*date),
            detail: text::busiest_day_detail(
                &self.words,
                self.duration(day.worked_ms),
                day.turns,
                self.number(day.turns),
            ),
            chart: Some(Chart::Columns {
                values: self.weeks(),
                marked: week(*date),
                from: self.day(NaiveDate::from_ymd_opt(self.year, 1, 1)?),
                to: self.day(last),
            }),
            ..Card::default()
        })
    }

    fn time_of_day(&self) -> Option<Card> {
        if self.told.days.len() < ENOUGH_DAYS {
            return None;
        }
        let hours = &self.told.hours;
        let hour = (0..24).rev().max_by_key(|hour| hours[*hour])?;
        Some(Card {
            kind: CardKind::TimeOfDay,
            lead: text::time_of_day_lead(&self.words),
            figure: self.hour(hour),
            detail: text::time_of_day_detail(&self.words, self.percent(hours[hour])),
            chart: Some(Chart::Columns {
                values: hours.to_vec(),
                marked: hour,
                from: self.hour(0),
                to: self.hour(23),
            }),
            ..Card::default()
        })
    }

    fn longest(&self) -> Option<Card> {
        let turn = self.told.longest.as_ref()?;
        let day = self.day(turn.day);
        (turn.worked_ms >= ENOUGH_LONGEST_MS).then(|| Card {
            kind: CardKind::LongestTurn,
            lead: text::longest_lead(&self.words),
            figure: self.duration(turn.worked_ms),
            detail: match &turn.model {
                Some(model) => text::longest_detail(&self.words, day, model.clone()),
                None => day,
            },
            ..Card::default()
        })
    }

    fn streak_card(&self) -> Option<Card> {
        let w = &self.words;
        let streak = self.streak()?;
        (streak.days >= ENOUGH_STREAK).then(|| Card {
            kind: CardKind::Streak,
            lead: text::streak_lead(w),
            figure: self.number(streak.days),
            unit: text::streak_unit(w, streak.days),
            detail: text::streak_detail(w, self.day(streak.from), self.day(streak.to)),
            chart: None,
        })
    }

    fn pull_requests(&self) -> Option<Card> {
        let w = &self.words;
        let PullRequests { opened, merged } = self.told.pull_requests;
        (opened >= ENOUGH_PULL_REQUESTS).then(|| Card {
            kind: CardKind::PullRequests,
            lead: text::pull_requests_lead(w),
            figure: self.number(opened),
            unit: text::pull_requests_unit(w, opened),
            detail: merged
                .map(|merged| text::pull_requests_detail(w, self.number(merged)))
                .unwrap_or_default(),
            chart: None,
        })
    }

    fn interns(&self) -> Option<Card> {
        let w = &self.words;
        let interns = &self.told.interns;
        let turns = interns.iter().map(|intern| intern.turns).sum();
        let worked = interns.iter().map(|intern| intern.worked_ms).sum();
        (turns >= ENOUGH_INTERN_TURNS).then(|| Card {
            kind: CardKind::Interns,
            lead: text::interns_lead(w),
            figure: self.number(turns),
            unit: text::turns_unit(w, turns),
            detail: text::interns_detail(w, self.duration(worked), self.percent(turns)),
            chart: Some(Chart::Interns {
                rows: interns
                    .iter()
                    .filter_map(|intern| {
                        Some(InternRow {
                            face: intern.face.clone()?,
                            value: self.number(intern.turns),
                        })
                    })
                    .take(ROWS)
                    .collect(),
            }),
        })
    }

    fn poster(&self) -> Poster {
        let w = &self.words;
        let hours = self.worked_ms() / HOUR_MS;
        let turns = (
            self.number(self.turns()),
            text::share_turns(w, self.turns()),
        );
        // The hours lead unless there are none to show.
        let (hero, mut facts) = if hours > 0 {
            let hero = (w.number(hours as i64), text::share_hours(w, hours as i64));
            (hero, vec![turns])
        } else {
            (turns, Vec::new())
        };
        if let Some(streak) = self.streak().filter(|streak| streak.days >= ENOUGH_STREAK) {
            facts.push((
                text::share_days(w, streak.days, self.number(streak.days)),
                text::share_streak(w),
            ));
        }
        let opened = self.told.pull_requests.opened;
        if opened >= ENOUGH_PULL_REQUESTS {
            facts.push((self.number(opened), text::share_pull_requests(w, opened)));
        }
        Poster {
            title: text::share_name(w, self.year.to_string()),
            hero,
            facts,
            model: ranked(&self.told.models)
                .first()
                .map(|(model, _)| (text::share_model(w), (*model).clone())),
            weeks: self.weeks(),
            interns: self
                .told
                .interns
                .iter()
                .filter_map(|intern| Some(intern.face.as_ref()?.avatar.clone()))
                .take(ROWS)
                .collect(),
        }
    }

    fn turns(&self) -> u32 {
        self.told.hours.iter().sum()
    }

    fn worked_ms(&self) -> u64 {
        self.told.days.values().map(|day| day.worked_ms).sum()
    }

    /// The first and the last day with a turn.
    fn span(&self) -> Option<(NaiveDate, NaiveDate)> {
        let mut days = self.told.days.keys().copied();
        let first = days.next()?;
        Some((first, days.next_back().unwrap_or(first)))
    }

    /// The longest run of days with a turn on each, the earlier of two equal.
    fn streak(&self) -> Option<Streak> {
        let mut best: Option<Streak> = None;
        let mut from = None;
        let mut before: Option<NaiveDate> = None;
        for &day in self.told.days.keys() {
            if before.and_then(|before| before.checked_add_days(Days::new(1))) != Some(day) {
                from = Some(day);
            }
            before = Some(day);
            let from = from?;
            let days = (day - from).num_days() as u32 + 1;
            if best.as_ref().is_none_or(|best| days > best.days) {
                best = Some(Streak {
                    days,
                    from,
                    to: day,
                });
            }
        }
        best
    }

    /// Turns in each week from 1 January to the last day with one.
    fn weeks(&self) -> Vec<u32> {
        let mut weeks = Vec::new();
        for (date, day) in &self.told.days {
            weeks.resize(week(*date) + 1, 0);
            weeks[week(*date)] += day.turns;
        }
        weeks
    }

    fn percent(&self, turns: u32) -> i64 {
        (f64::from(turns) * 100. / f64::from(self.turns().max(1))).round() as i64
    }

    fn number(&self, value: u32) -> String {
        self.words.number(i64::from(value))
    }

    fn day(&self, date: NaiveDate) -> String {
        self.words
            .month_day(date.year(), date.month() as u8, date.day() as u8)
            .unwrap_or_default()
    }

    fn hour(&self, hour: usize) -> String {
        if self.words.locale() != Locale::En {
            return format!("{hour}:00");
        }
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{} {half}", (hour + 11) % 12 + 1)
    }

    fn duration(&self, ms: u64) -> String {
        let (hours, minutes) = (ms / HOUR_MS, ms % HOUR_MS / MINUTE_MS);
        let number = |value: u64| self.words.number(value as i64);
        match (hours, minutes) {
            (0, _) => text::minutes(&self.words, number(minutes)),
            // Minutes no longer matter next to a day's worth of hours.
            (24.., _) | (_, 0) => text::hours(&self.words, number(hours)),
            _ => text::hours_minutes(&self.words, number(hours), number(minutes)),
        }
    }
}

fn week(date: NaiveDate) -> usize {
    date.ordinal0() as usize / 7
}

fn ranked(counts: &BTreeMap<String, u32>) -> Vec<(&String, u32)> {
    let mut rows: Vec<_> = counts.iter().map(|(name, count)| (name, *count)).collect();
    rows.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    rows
}
