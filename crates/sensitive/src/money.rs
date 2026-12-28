//! Money amounts: `$12.50`, `€1,200`, `0.42 USD`, `$(1,234.50)`.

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

/// The amount that starts at `at`: at its sign, its currency code or, with
/// the currency behind it, its number.
pub(crate) fn at(line: &str, at: usize) -> Option<Range<usize>> {
    let text = line.get(at..)?;
    if text.starts_with('$') {
        return dollars(line, at);
    }
    if let Some(sign) = SIGNS.iter().find(|sign| text.starts_with(**sign)) {
        let number = after_space(line, at + sign.len());
        return Some(at..Number::at(line, number)?.end);
    }
    if run::before(line, at).is_some_and(|byte| run::word(byte) || matches!(byte, b'.' | b',')) {
        return None;
    }
    if let Some(code) = CODES.iter().find(|code| text.starts_with(**code)) {
        let number = after_space(line, at + code.len());
        return Some(at..Number::at(line, number)?.end);
    }
    let currency = after_space(line, Number::at(line, at)?.end);
    let rest = &line[currency..];
    let sign = SIGNS.iter().chain(CODES).find(|c| rest.starts_with(**c))?;
    let end = currency + sign.len();
    (!line[end..].starts_with(|c: char| c.is_alphanumeric())).then_some(at..end)
}

/// `$1` is also an argument in shells, a field in awk, a group in patterns
/// and a parameter in SQL, and Swift has `$0.1`. A small round amount needs
/// more to go by.
fn dollars(line: &str, at: usize) -> Option<Range<usize>> {
    // `US$12`, but neither `INS_$7B` nor `event.$262`.
    let country = run::start(line, at, |byte| run::word(byte) || byte == b'.');
    if at - country > 2 || line[country..at].contains(|c: char| !c.is_ascii_uppercase()) {
        return None;
    }
    let number = Number::at(line, at + 1)?;
    let rest = &line[number.end..];
    let per_unit = rest.starts_with(" per ")
        || rest.strip_prefix('/').is_some_and(|unit| {
            let unit = &unit[..run::end(unit, 0, run::alphanumeric)];
            UNITS.contains(&unit)
        });
    // Prose goes on in small letters, SQL in capitals: `WHEN $16 THEN`.
    let in_prose = number.digits >= 2
        && line[..at]
            .trim_end()
            .chars()
            .next_back()
            .is_none_or(|c| c.is_alphabetic() || ":~≈<>".contains(c))
        && rest
            .trim_start()
            .chars()
            .next()
            .is_none_or(|c| c.is_alphabetic() && !c.is_uppercase() || ".:!?)\"".contains(c));
    let amount = number.exact || number.digits >= 3 || per_unit || in_prose;
    amount.then_some(at..number.end)
}

/// `at`, or the byte behind one space there.
fn after_space(line: &str, at: usize) -> usize {
    at + usize::from(line[at..].starts_with(' '))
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
    /// The number at `at`. Accounts put one below zero in parentheses.
    fn at(line: &str, at: usize) -> Option<Self> {
        if !line[at..].starts_with('(') {
            return Self::positive(line, at);
        }
        // `$(12)` is code.
        let number = Self::positive(line, at + 1).filter(|number| number.exact)?;
        line[number.end..].starts_with(')').then_some(Self {
            end: number.end + 1,
            ..number
        })
    }

    fn positive(line: &str, at: usize) -> Option<Self> {
        let digit = |byte: u8| byte.is_ascii_digit();
        let bytes = line.as_bytes();
        let whole = run::end(line, at, digit);
        let mut number = Self {
            end: whole,
            digits: whole - at,
            exact: false,
        };
        while bytes.get(number.end) == Some(&b',')
            && run::end(line, number.end + 1, digit) == number.end + 4
        {
            number.end += 4;
            number.exact = true;
        }
        if bytes.get(number.end) == Some(&b'.') {
            let decimals = run::end(line, number.end + 1, digit);
            if decimals > number.end + 1 {
                number.exact |= number.digits > 1 || decimals > number.end + 2;
                number.end = decimals;
            }
        }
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
}
