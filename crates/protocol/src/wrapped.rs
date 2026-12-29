//! Wrapped: a year with agents, told card by card.
//!
//! Each engine reads its own computer's [`Year`] from the chats it ran. A
//! client collects the years of the computers it can reach and hands them to
//! the engine it is connected to, which tells them as one [`Story`] in posters.
//! Clients only show those, so every one of them has the same cards and what
//! people see is what they share.
use crate::interns::InternAvatar;
pub use crate::methods::{WRAPPED_STORY as STORY, WRAPPED_YEAR as YEAR};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Fewer turns than this say nothing about a year, and there is no story.
pub const ENOUGH_TURNS: u32 = 20;

/// Which Wrapped a date belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edition {
    pub year: i32,
    /// Whether the app points it out: from 20 December to 15 January.
    pub announced: bool,
}

impl Edition {
    /// The year being told on `today`: this one from 20 December, before that
    /// the last one.
    pub fn on(today: NaiveDate) -> Self {
        let ending = today.month() == 12 && today.day() >= 20;
        Self {
            year: today.year() - i32::from(!ending),
            announced: ending || today.month() == 1 && today.day() <= 15,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct YearRequest {
    pub year: i32,
    /// Days and hours are the reader's, wherever the computer is.
    pub timezone: Option<String>,
}

/// What agents did in one computer's Zuse chats in a year.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Year {
    /// Chats in which an agent took a turn.
    pub chats: u32,
    /// By date, only days with a turn.
    pub days: BTreeMap<NaiveDate, Day>,
    /// Turns started in each hour of the day.
    pub hours: [u32; 24],
    /// Turns by model name.
    pub models: BTreeMap<String, u32>,
    pub longest: Option<LongestTurn>,
    pub pull_requests: PullRequests,
    pub interns: Vec<InternYear>,
    pub spent: Spent,
}

/// The tokens of those chats, and what they cost at API prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Spent {
    /// Read and written, in each month.
    pub tokens: [u64; 12],
    /// How many of them the models wrote.
    pub written: u64,
    /// US dollars by model name, only models with a known price.
    pub cost: BTreeMap<String, f64>,
    /// Whether some of the tokens have no known price.
    pub unpriced: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Day {
    pub turns: u32,
    /// Time agents worked, without the time they waited for an answer.
    pub worked_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LongestTurn {
    pub worked_ms: u64,
    pub day: NaiveDate,
    #[serde(default)]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequests {
    pub opened: u32,
    /// Absent unless Zuse knows how every one of them ended.
    pub merged: Option<u32>,
}

/// One Intern's part of a computer's year. Its threads can run on other
/// computers than its home, so several years may name it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InternYear {
    pub id: String,
    /// Known only on its home computer.
    pub face: Option<InternFace>,
    pub turns: u32,
    pub worked_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternFace {
    pub name: String,
    pub avatar: InternAvatar,
    /// Its own picture, a data URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StoryRequest {
    pub year: i32,
    pub years: Vec<Year>,
    /// Names of the computers whose year could not be read.
    pub missing: Vec<String>,
    /// The language to tell it in; English when absent or unknown.
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Story {
    pub title: String,
    /// Empty with fewer than [`ENOUGH_TURNS`]. The last one sums up the year.
    pub cards: Vec<Card>,
    /// The computers that could not be counted, in a sentence; empty when all
    /// of them were.
    pub missing: String,
    /// How the numbers are counted, one sentence each.
    pub notes: Vec<String>,
    /// What to say when posting a card.
    pub post: String,
}

/// One idea as a poster to look at and to share, 1080 by 1350 pixels. It
/// names no project or computer, and only the one called `expenses` shows
/// money.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Card {
    /// What it is about, for a file name, such as `longest-turn`.
    pub name: String,
    /// A base64 PNG.
    pub picture: String,
    /// The picture in words.
    pub alt: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edition_turns_over_in_late_december() {
        let on = |year, month, day| Edition::on(NaiveDate::from_ymd_opt(year, month, day).unwrap());
        let edition = |year, announced| Edition { year, announced };
        assert_eq!(on(2026, 12, 19), edition(2025, false));
        assert_eq!(on(2026, 12, 20), edition(2026, true));
        assert_eq!(on(2027, 1, 15), edition(2026, true));
        assert_eq!(on(2027, 1, 16), edition(2026, false));
        assert_eq!(on(2027, 12, 1), edition(2026, false));
    }
}
