//! Five-field cron in IANA timezones. Cursors are UTC instants, strictly increasing.
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use zuse_protocol::automation::AutomationTrigger;

type Result<T> = std::result::Result<T, String>;
struct Cron {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days: Vec<u32>,
    months: Vec<u32>,
    weekdays: Vec<u32>,
    any_day: bool,
    any_weekday: bool,
}
impl Cron {
    fn parse(text: &str) -> Result<Self> {
        let fields: Vec<_> = text.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("Use five cron fields: minute hour day month weekday".into());
        }
        Ok(Self {
            minutes: field(fields[0], 0, 59, &[])?,
            hours: field(fields[1], 0, 23, &[])?,
            days: field(fields[2], 1, 31, &[])?,
            months: field(
                fields[3],
                1,
                12,
                &[
                    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV",
                    "DEC",
                ],
            )?,
            weekdays: field(
                fields[4],
                0,
                6,
                &["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"],
            )?,
            any_day: fields[2] == "*",
            any_weekday: fields[4] == "*",
        })
    }
    fn date_matches(&self, date: NaiveDate) -> bool {
        let day = self.days.contains(&date.day());
        let weekday = self
            .weekdays
            .contains(&date.weekday().num_days_from_sunday());
        self.months.contains(&date.month())
            && match (self.any_day, self.any_weekday) {
                (true, _) => weekday,
                (_, true) => day,
                _ => day || weekday,
            }
    }
}
fn field(text: &str, min: u32, max: u32, names: &[&str]) -> Result<Vec<u32>> {
    let number = |value: &str| -> Result<u32> {
        let upper = value.to_ascii_uppercase();
        let n = names
            .iter()
            .position(|name| *name == upper)
            .map(|i| i as u32 + min)
            .or_else(|| value.parse().ok())
            .ok_or_else(|| format!("Invalid cron field: {text}"))?;
        if n < min || n > max {
            return Err(format!("Cron field out of range: {text}"));
        }
        Ok(n)
    };
    let mut values = Vec::new();
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (
                r,
                s.parse::<u32>()
                    .ok()
                    .filter(|s| *s > 0 && *s <= max + 1)
                    .ok_or("Invalid cron step")?,
            ),
            None => (part, 1),
        };
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a)?, number(b)?)
        } else {
            let n = number(range)?;
            (n, if part.contains('/') { max } else { n })
        };
        if start > end {
            return Err("Reversed cron range".into());
        }
        values.extend((start..=end).step_by(step as usize));
    }
    values.sort_unstable();
    values.dedup();
    if values.is_empty() {
        return Err("Empty cron field".into());
    }
    Ok(values)
}

pub fn next(trigger: &AutomationTrigger, after: i64) -> Result<Option<i64>> {
    let AutomationTrigger::Schedule {
        cron,
        timezone,
        once_at,
    } = trigger
    else {
        return Ok(None);
    };
    let timezone: chrono_tz::Tz = timezone.parse().map_err(|_| "Invalid IANA timezone")?;
    if let Some(at) = once_at {
        let at = chrono::DateTime::parse_from_rfc3339(at)
            .map_err(|_| "Run-once time needs an ISO timestamp with a timezone offset")?
            .timestamp_millis();
        return Ok((at > after).then_some(at));
    }
    let cron = Cron::parse(cron)?;
    let after_date = Utc
        .timestamp_millis_opt(after)
        .single()
        .ok_or("Invalid schedule cursor")?;
    // Start with the entire local day so the second occurrence in a DST fold is considered.
    let mut date = after_date.with_timezone(&timezone).date_naive();
    for _ in 0..(366 * 8) {
        if cron.date_matches(date) {
            let mut best = None;
            for hour in &cron.hours {
                for minute in &cron.minutes {
                    let local = date
                        .and_hms_opt(*hour, *minute, 0)
                        .ok_or("Invalid cron time")?;
                    let mapped = timezone.from_local_datetime(&local);
                    for candidate in [mapped.earliest(), mapped.latest()].into_iter().flatten() {
                        let at = candidate.timestamp_millis();
                        if at > after && best.is_none_or(|old| at < old) {
                            best = Some(at);
                        }
                    }
                }
            }
            if best.is_some() {
                return Ok(best);
            }
        }
        date = date.succ_opt().ok_or("Schedule date overflow")?;
    }
    Err("Cron has no occurrence within eight years".into())
}

pub fn validate(trigger: &AutomationTrigger) -> Result<()> {
    next(
        trigger,
        Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis(),
    )
    .map(|_| ())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn trigger(cron: &str, tz: &str) -> AutomationTrigger {
        AutomationTrigger::Schedule {
            cron: cron.into(),
            timezone: tz.into(),
            once_at: None,
        }
    }
    fn ms(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .timestamp_millis()
    }
    #[test]
    fn cron_cursors_timezones_and_ranges() {
        let t = trigger("*/15 9-17 * * MON-FRI", "Asia/Kolkata");
        assert_eq!(
            next(&t, ms("2026-11-09T03:30:00Z")).unwrap(),
            Some(ms("2026-11-09T03:45:00Z"))
        );
        assert!(validate(&trigger("0 0 30 FEB *", "UTC")).is_err());
        for c in ["* * * *", "*/0 * * * *", "60 * * * *", "* * * * BAD"] {
            assert!(validate(&trigger(c, "UTC")).is_err());
        }
    }
    #[test]
    fn dst_gaps_and_folds_are_ordered() {
        let t = trigger("30 1 * * *", "America/New_York");
        assert_eq!(
            next(&t, ms("2026-11-01T05:30:00Z")).unwrap(),
            Some(ms("2026-11-01T06:30:00Z"))
        );
        let t = trigger("30 2 * * *", "America/New_York");
        assert_eq!(
            next(&t, ms("2026-03-08T06:59:00Z")).unwrap(),
            Some(ms("2026-03-09T06:30:00Z"))
        );
    }
    #[test]
    fn once_is_strict_and_validated() {
        let t = AutomationTrigger::Schedule {
            cron: String::new(),
            timezone: "UTC".into(),
            once_at: Some("2026-11-10T10:00:00Z".into()),
        };
        assert_eq!(next(&t, ms("2026-11-10T10:00:00Z")).unwrap(), None);
        assert!(
            validate(&AutomationTrigger::Schedule {
                cron: "* * * * *".into(),
                timezone: "bad".into(),
                once_at: None
            })
            .is_err()
        );
    }
}
