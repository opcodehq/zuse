//! Numbers, dates and lengths of time as the reader writes them.
use chrono::{Datelike, NaiveDate};
use zuse_i18n::{Locale, Localizer, messages::wrapped as text};
use zuse_protocol::usage_format;

const MINUTE_MS: u64 = 60_000;

pub struct Words(pub Localizer);

impl Words {
    pub fn number(&self, value: u32) -> String {
        self.0.number(i64::from(value))
    }

    /// Rounded as in the usage dashboard, such as 1.8B.
    pub fn tokens(&self, value: u64) -> String {
        usage_format::tokens(value)
    }

    /// Whole ones: nobody misses the cents of a year.
    pub fn dollars(&self, value: f64) -> String {
        text::dollars(&self.0, self.0.number(value.round() as i64))
    }

    /// `share` is from 0 to 1.
    pub fn percent(&self, share: f32) -> i64 {
        (share * 100.).round() as i64
    }

    pub fn day(&self, date: NaiveDate) -> String {
        self.0
            .month_day(date.year(), date.month() as u8, date.day() as u8)
            .unwrap_or_default()
    }

    pub fn month(&self, date: NaiveDate) -> String {
        self.0
            .month(date.year(), date.month() as u8)
            .unwrap_or_default()
    }

    pub fn hour(&self, hour: usize) -> String {
        if self.0.locale() != Locale::En {
            return format!("{hour}:00");
        }
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{} {half}", (hour + 11) % 12 + 1)
    }

    pub fn duration(&self, ms: u64) -> String {
        let minutes = ms / MINUTE_MS;
        let (hours, minutes) = (minutes / 60, minutes % 60);
        let number = |value: u64| self.0.number(value as i64);
        let duration = match (hours, minutes) {
            (0, _) => text::minutes(&self.0, number(minutes)),
            // Minutes no longer matter next to a day's worth of hours.
            (24.., _) | (_, 0) => text::hours(&self.0, number(hours)),
            _ => text::hours_minutes(&self.0, number(hours), number(minutes)),
        };
        // A line does not break inside it.
        duration.replace(' ', "\u{a0}")
    }
}
