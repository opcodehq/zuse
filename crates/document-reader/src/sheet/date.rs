//! Dates, which sheets store as a count of days.
use chrono::{Datelike, Days, Month, NaiveDate};

/// The day after 9999-12-31, where spreadsheets stop counting.
const END: u64 = 2_958_466;

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Date {
    pub year: u64,
    /// From 1 for January.
    pub month: u8,
    pub day: u64,
    /// From 0 for Sunday.
    pub weekday: usize,
}

impl Date {
    /// The date `days` after the last of 1899. The count includes a
    /// 29 February 1900 that never was, a mistake every spreadsheet repeats
    /// so that its dates agree with the others.
    pub fn from_days(days: u64) -> Option<Self> {
        let real_days = match days {
            0..60 => days + 1,
            60..END => days,
            _ => return None,
        };
        let date = NaiveDate::from_ymd_opt(1899, 12, 30)?.checked_add_days(Days::new(real_days))?;
        let (year, month, day) = match days {
            0 => (1900, 1, 0),
            60 => (1900, 2, 29),
            _ => (date.year() as u64, date.month() as u8, date.day().into()),
        };
        Some(Self {
            year,
            month,
            day,
            weekday: (days as usize + 6) % 7,
        })
    }

    pub fn month_name(self) -> &'static str {
        Month::try_from(self.month).map_or("", |month| month.name())
    }

    pub fn weekday_name(self) -> &'static str {
        WEEKDAYS[self.weekday]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_count_from_1900_with_its_extra_leap_day() {
        let date = |days| {
            let date = Date::from_days(days).unwrap();
            (date.year, date.month, date.day, date.weekday_name())
        };
        assert_eq!(date(1), (1900, 1, 1, "Sunday"));
        assert_eq!(date(59), (1900, 2, 28, "Tuesday"));
        assert_eq!(date(60), (1900, 2, 29, "Wednesday"));
        assert_eq!(date(61), (1900, 3, 1, "Thursday"));
        assert_eq!(date(45_351), (2024, 2, 29, "Thursday"));
        assert_eq!(date(END - 1), (9999, 12, 31, "Friday"));
        assert_eq!(Date::from_days(END), None);
    }
}
