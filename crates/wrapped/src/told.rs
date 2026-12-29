//! What several computers' years add up to, and what stands out in it.
use chrono::{Datelike, Days, NaiveDate, Weekday};
use std::collections::BTreeMap;
use zuse_protocol::wrapped::*;

pub const HOUR_MS: u64 = 3_600_000;

/// A day or an hour stands out only among this many days.
const ENOUGH_DAYS: usize = 5;
const ENOUGH_STREAK: u32 = 3;
const ENOUGH_PULL_REQUESTS: u32 = 3;
const ENOUGH_INTERN_TURNS: u32 = 5;
const ENOUGH_LONGEST_MS: u64 = HOUR_MS / 6;
const ENOUGH_TOKENS: u64 = 100_000;
const ENOUGH_DOLLARS: f64 = 1.;

pub struct Streak {
    pub days: u32,
    pub from: NaiveDate,
    pub to: NaiveDate,
}

pub struct InternWork {
    pub turns: u32,
    pub worked_ms: u64,
    /// The busiest first.
    pub faces: Vec<(InternFace, u32)>,
}

pub struct Told {
    pub year: i32,
    all: Year,
}

impl Told {
    pub fn of(year: i32, years: &[Year]) -> Self {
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
            for (model, turns) in &year.models {
                *all.models.entry(model.clone()).or_default() += turns;
            }
            let worked =
                |turn: &Option<LongestTurn>| turn.as_ref().map_or(0, |turn| turn.worked_ms);
            if worked(&year.longest) > worked(&all.longest) {
                all.longest = year.longest.clone();
            }
            all.pull_requests.opened += year.pull_requests.opened;
            if year.pull_requests.opened > 0 {
                merged = merged.zip(year.pull_requests.merged).map(|(a, b)| a + b);
            }
            for (sum, tokens) in all.spent.tokens.iter_mut().zip(year.spent.tokens) {
                *sum += tokens;
            }
            all.spent.written += year.spent.written;
            all.spent.unpriced |= year.spent.unpriced;
            for (model, cost) in &year.spent.cost {
                *all.spent.cost.entry(model.clone()).or_default() += cost;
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
        Self { year, all }
    }

    pub fn turns(&self) -> u32 {
        self.all.hours.iter().sum()
    }

    pub fn chats(&self) -> u32 {
        self.all.chats
    }

    pub fn days(&self) -> &BTreeMap<NaiveDate, Day> {
        &self.all.days
    }

    pub fn worked_ms(&self) -> u64 {
        self.all.days.values().map(|day| day.worked_ms).sum()
    }

    /// `turns` of all turns, from 0 to 1.
    pub fn share(&self, turns: u32) -> f32 {
        turns as f32 / self.turns().max(1) as f32
    }

    pub fn first_day(&self) -> Option<NaiveDate> {
        self.all.days.keys().next().copied()
    }

    /// The most used first.
    pub fn models(&self) -> Vec<(&String, u32)> {
        ranked(&self.all.models)
    }

    /// The day with the most turns, the earlier of two equal ones.
    pub fn busiest_day(&self) -> Option<(NaiveDate, Day)> {
        let days = &self.all.days;
        let busiest = days
            .iter()
            .rev()
            .max_by_key(|(_, day)| (day.turns, day.worked_ms))?;
        (days.len() >= ENOUGH_DAYS).then_some((*busiest.0, *busiest.1))
    }

    /// Turns started in each hour of the day.
    pub fn hours(&self) -> &[u32; 24] {
        &self.all.hours
    }

    pub fn busiest_hour(&self) -> Option<usize> {
        let busiest = (0..24).rev().max_by_key(|hour| self.all.hours[*hour])?;
        (self.all.days.len() >= ENOUGH_DAYS).then_some(busiest)
    }

    pub fn spent(&self) -> Option<&Spent> {
        let spent = &self.all.spent;
        (spent.tokens.iter().sum::<u64>() >= ENOUGH_TOKENS).then_some(spent)
    }

    /// US dollars at API prices.
    pub fn cost(&self) -> Option<f64> {
        let cost = self.all.spent.cost.values().sum();
        (cost >= ENOUGH_DOLLARS).then_some(cost)
    }

    pub fn weekend_turns(&self) -> u32 {
        let weekend = |day: &NaiveDate| matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
        let days = self.all.days.iter().filter(|(day, _)| weekend(day));
        days.map(|(_, day)| day.turns).sum()
    }

    pub fn longest(&self) -> Option<&LongestTurn> {
        let longest = self.all.longest.as_ref()?;
        (longest.worked_ms >= ENOUGH_LONGEST_MS).then_some(longest)
    }

    /// The longest run of days with a turn on each, the earlier of two equal.
    pub fn streak(&self) -> Option<Streak> {
        let mut best: Option<Streak> = None;
        let mut from = None;
        let mut before: Option<NaiveDate> = None;
        for &day in self.all.days.keys() {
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
        best.filter(|streak| streak.days >= ENOUGH_STREAK)
    }

    pub fn pull_requests(&self) -> Option<PullRequests> {
        let made = self.all.pull_requests;
        (made.opened >= ENOUGH_PULL_REQUESTS).then_some(made)
    }

    pub fn interns(&self) -> Option<InternWork> {
        let interns = &self.all.interns;
        let turns = interns.iter().map(|intern| intern.turns).sum();
        let faces: Vec<_> = interns
            .iter()
            .filter_map(|intern| Some((intern.face.clone()?, intern.turns)))
            .collect();
        (turns >= ENOUGH_INTERN_TURNS && !faces.is_empty()).then(|| InternWork {
            turns,
            worked_ms: interns.iter().map(|intern| intern.worked_ms).sum(),
            faces,
        })
    }
}

fn ranked(counts: &BTreeMap<String, u32>) -> Vec<(&String, u32)> {
    let mut rows: Vec<_> = counts.iter().map(|(name, count)| (name, *count)).collect();
    rows.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    rows
}
