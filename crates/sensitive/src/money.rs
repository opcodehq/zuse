//! Money amounts: `$12.50`, `€1,200`, `0.42 USD`, `1 234,50 €`, `-$3.20`.

use crate::run;
use std::ops::Range;

/// Signs no programming language gives a meaning.
const SIGNS: &[&str] = &["€", "£", "¥", "₹"];
const CODES: &[&str] = &["USD", "EUR", "GBP"];
/// What a price is per, after the slash.
const UNITS: &[&str] = &[
    "mo", "month", "yr", "year", "week", "day", "hr", "hour", "min", "minute", "user", "seat",
    "1K", "1M", "M", "GB",
];

/// The amount that starts at `start`: at its minus, its sign, its currency
/// code or, with the currency behind it, its number.
pub(crate) fn at(line: &str, start: usize) -> Option<Range<usize>> {
    let minus = line.get(start..)?.strip_prefix(['-', '−']);
    // In `$5-$10` it is a dash.
    let minus = minus.filter(|_| !run::before(line, start).is_some_and(run::word));
    let at = minus.map_or(start, |rest| line.len() - rest.len());
    let end = if line[at..].starts_with('$') {
        dollars(line, start, at)
    } else {
        other_currency(line, at)
    };
    Some(start..end?)
}

/// The end of the amount at `at` that does not start with a dollar sign.
fn other_currency(line: &str, at: usize) -> Option<usize> {
    let text = &line[at..];
    if let Some(sign) = SIGNS.iter().find(|sign| text.starts_with(**sign)) {
        let number = after_space(line, at + sign.len());
        return Some(Number::at(line, number)?.end);
    }
    let before = run::before(line, at);
    if before.is_some_and(|byte| run::word(byte) || matches!(byte, b'.' | b',')) {
        return None;
    }
    if let Some(code) = CODES.iter().find(|code| text.starts_with(**code)) {
        let number = after_space(line, at + code.len());
        return Some(Number::at(line, number)?.end);
    }
    let number = Number::before_currency(line, at)?;
    let currency = after_space(line, number.end);
    let rest = &line[currency..];
    if let Some(sign) = SIGNS.iter().chain(CODES).find(|c| rest.starts_with(**c)) {
        let end = currency + sign.len();
        return (!line[end..].starts_with(|c: char| c.is_alphanumeric())).then_some(end);
    }
    // Canada and much of Europe write `21,50 $`. With a name behind it, the
    // sign belongs to a variable, and in `~/22.04 $ ls` to a prompt.
    let behind = rest.strip_prefix('$').filter(|_| currency > number.end)?;
    let has_cents = run::before(line, number.end.checked_sub(2)?) == Some(b',');
    let ends = |c: char| c.is_whitespace() || ".,;:!?)".contains(c);
    let amount = (number.exact || has_cents)
        && before != Some(b'/')
        && behind.chars().next().is_none_or(ends);
    amount.then_some(currency + 1)
}

/// `$1` is also an argument in shells, a field in awk, a group in patterns
/// and a parameter in SQL, and Swift has `$0.1`. A small round amount needs
/// more to go by. The sign is at `at`, and a minus before it at `start`.
fn dollars(line: &str, start: usize, at: usize) -> Option<usize> {
    // `US$12`, but neither `INS_$7B` nor `event.$262`.
    let country = run::start(line, at, |byte| run::word(byte) || byte == b'.');
    if at - country > 2 || line[country..at].contains(|c: char| !c.is_ascii_uppercase()) {
        return None;
    }
    let behind = after_space(line, at + 1);
    let number = Number::at(line, behind)?;
    // `$ 100` can be a prompt and what someone typed there.
    if behind > at + 1 && !number.exact {
        return None;
    }
    let rest = &line[number.end..];
    let per_unit = rest.starts_with(" per ")
        || rest.strip_prefix('/').is_some_and(|unit| {
            let unit = &unit[..run::end(unit, 0, run::alphanumeric)];
            UNITS.contains(&unit)
        });
    // Prose goes on in small letters, SQL in capitals: `WHEN $16 THEN`.
    let small = |c: char| c.is_alphabetic() && !c.is_uppercase();
    let goes_on = match rest.strip_prefix(',') {
        // `$10, $11` are parameters.
        Some(rest) => rest.trim_start().starts_with(small),
        None => rest
            .trim_start()
            .chars()
            .next()
            .is_none_or(|c| small(c) || ".:!?)\"".contains(c)),
    };
    let in_prose = number.digits >= 2
        && line[..start]
            .trim_end()
            .chars()
            .next_back()
            .is_none_or(|c| c.is_alphabetic() || ":~≈<>".contains(c))
        && goes_on;
    let amount = number.exact || number.digits >= 3 || per_unit || in_prose;
    amount.then_some(number.end)
}

/// `at`, or behind the space there. Typography has two that keep a number and
/// its currency on one line.
fn after_space(line: &str, at: usize) -> usize {
    let space = line[at..].strip_prefix([' ', '\u{a0}', '\u{202f}']);
    space.map_or(at, |rest| line.len() - rest.len())
}

struct Number {
    end: usize,
    /// Digits before the first separator.
    digits: usize,
    /// It has cents, thousands separators or a magnitude (`$1.2M`), which an
    /// argument does not.
    exact: bool,
}

impl Number {
    /// The number at `at`. One below zero has a minus or, in accounts, stands
    /// in parentheses.
    fn at(line: &str, at: usize) -> Option<Self> {
        let close = match line.as_bytes().get(at)? {
            b'-' => "",
            b'(' => ")",
            _ => return Self::positive(line, at),
        };
        // `$-1` and `$(12)` are code.
        let number = Self::positive(line, at + 1).filter(|number| number.exact)?;
        line[number.end..].starts_with(close).then_some(Self {
            end: number.end + close.len(),
            ..number
        })
    }

    /// The number in front of a currency. There, spaces can group its digits,
    /// as in French: `1 234,50`.
    fn before_currency(line: &str, at: usize) -> Option<Self> {
        let mut start = at;
        let mut number = Self::at(line, at)?;
        // Billions have three more groups.
        for _ in 0..3 {
            let next = after_space(line, number.end);
            let is_group = number.digits <= 3 && number.end == start + number.digits;
            let group = Self::positive(line, next).filter(|group| is_group && group.digits == 3);
            let Some(group) = group else { break };
            start = next;
            number = Self {
                exact: true,
                ..group
            };
        }
        Some(number)
    }

    fn positive(line: &str, at: usize) -> Option<Self> {
        let point = Self::written(line, at, b',', b'.');
        // Most of Europe has `1.234,50`.
        let comma = Self::written(line, at, b'.', b',');
        let mut number = if comma.end > point.end { comma } else { point };
        let magnitude = run::end(line, number.end, run::alphanumeric);
        if matches!(&line[number.end..magnitude], "k" | "K" | "M" | "B" | "bn") {
            number.end = magnitude;
            number.exact = true;
        }
        let rest = &line[number.end..];
        let goes_on = rest.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'))
            || rest
                .strip_prefix('.')
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        (number.digits > 0 && !goes_on).then_some(number)
    }

    /// The number at `at` with these signs between thousands and before cents.
    fn written(line: &str, at: usize, thousands: u8, cents: u8) -> Self {
        let digits_from = |at| run::end(line, at, |byte| byte.is_ascii_digit());
        let digits_behind = |sign: u8, at: usize| {
            let end = digits_from((at + 1).min(line.len()));
            (line.as_bytes().get(at) == Some(&sign) && end > at + 1).then_some(end)
        };
        let whole = digits_from(at);
        let mut number = Self {
            end: whole,
            digits: whole - at,
            exact: false,
        };
        while digits_behind(thousands, number.end) == Some(number.end + 4) {
            number.end += 4;
            number.exact = true;
        }
        if let Some(end) = digits_behind(cents, number.end) {
            // `$1,10` can be two arguments.
            number.exact |= cents == b'.' && (number.digits > 1 || end > number.end + 2);
            number.end = end;
        }
        number
    }
}
