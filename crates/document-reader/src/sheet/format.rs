//! Number formats, the codes like `#,##0.00;[Red]-0.00` or `d mmm yyyy` that
//! say how a cell shows the number it stores.
//!
//! Colors and fills are skipped. Fractions like `# ?/?` show as decimals.
use super::date::Date;
use std::fmt::Write;

/// Programs stop at 255 characters.
const MAX_CODE_BYTES: usize = 1_000;
/// How far a workbook that counts its days from 1904 is behind the others.
const DAYS_TO_1904: u64 = 1_462;
const SECONDS_PER_DAY: u64 = 86_400;

/// A format, with a section for each kind of number it tells apart.
#[derive(Debug, Clone)]
pub(super) struct NumberFormat {
    sections: Vec<Section>,
}

#[derive(Debug, Clone, Default)]
struct Section {
    /// The numbers it is for, when it names them itself.
    condition: Option<Condition>,
    /// It has a color, which isn't shown.
    colored: bool,
    tokens: Vec<Token>,
}

type Comparison = fn(&f64, &f64) -> bool;

#[derive(Debug, Clone, Copy)]
struct Condition {
    holds: Comparison,
    limit: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Literal(String),
    /// `0`, `#` or `?`, a place for one digit.
    Digit(char),
    Point,
    Comma,
    Percent,
    /// `E+` or `E-`, with the exponent's digits after it.
    Exponent {
        always_signed: bool,
    },
    /// The number without a format.
    General,
    /// `@`, which marks a section for text.
    Text,
    /// Part of a date or time, and how many letters it is written with.
    Time(Unit, usize),
    /// Time since midnight that doesn't start over, as in `[h]:mm`.
    Elapsed(Unit, usize),
    /// `AM/PM`, or with one letter `A/P`.
    HalfDay {
        short: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
}

impl NumberFormat {
    pub fn parse(code: &str) -> Self {
        let mut sections = vec![Section::default()];
        let mut rest = code;
        if code.is_empty() || code.len() > MAX_CODE_BYTES {
            rest = "General";
        }
        while let Some(character) = rest.chars().next() {
            let tokens = &mut sections.last_mut().expect("one at the start").tokens;
            let words = [
                ("General", Token::General),
                ("AM/PM", Token::HalfDay { short: false }),
                ("A/P", Token::HalfDay { short: true }),
                (
                    "E+",
                    Token::Exponent {
                        always_signed: true,
                    },
                ),
                (
                    "E-",
                    Token::Exponent {
                        always_signed: false,
                    },
                ),
            ];
            let word = words.into_iter().find(|(word, _)| {
                rest.get(..word.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(word))
            });
            if let Some((word, token)) = word {
                tokens.push(token);
                rest = &rest[word.len()..];
                continue;
            }
            rest = &rest[character.len_utf8()..];
            match character {
                ';' => sections.push(Section::default()),
                '0' | '#' | '?' => tokens.push(Token::Digit(character)),
                '.' => tokens.push(Token::Point),
                ',' => tokens.push(Token::Comma),
                '%' => tokens.push(Token::Percent),
                '@' => tokens.push(Token::Text),
                '"' => {
                    let (literal, after) = rest.split_once('"').unwrap_or((rest, ""));
                    tokens.push(Token::Literal(literal.to_owned()));
                    rest = after;
                }
                // The next character shows as it is, as a space of its
                // width, or as often as it takes to fill the cell.
                '\\' | '!' | '_' | '*' => {
                    let next = rest.chars().next().map(String::from).unwrap_or_default();
                    rest = &rest[next.len()..];
                    match character {
                        '_' => tokens.push(Token::Literal(" ".into())),
                        '*' => {}
                        _ => tokens.push(Token::Literal(next)),
                    }
                }
                '[' => {
                    let (inside, after) = rest.split_once(']').unwrap_or((rest, ""));
                    rest = after;
                    sections
                        .last_mut()
                        .expect("one at the start")
                        .bracket(inside);
                }
                _ => {
                    let same = |next: char| next.eq_ignore_ascii_case(&character);
                    let after = rest.trim_start_matches(same);
                    let width = rest.len() - after.len() + 1;
                    let token = match (character, width) {
                        // Years counted from the start of an era, which the
                        // usual year stands in for.
                        ('e', _) | ('b', 2..) => Some(Token::Time(Unit::Year, 4)),
                        // How formats from Japan and China write `ddd`.
                        ('a', 3..) => Some(Token::Time(Unit::Day, width)),
                        _ => unit(character).map(|unit| Token::Time(unit, width)),
                    };
                    if let Some(token) = token {
                        tokens.push(token);
                        rest = after;
                    } else if character == 'g' && after.starts_with('e') {
                        // The name of the era.
                        rest = after;
                    } else {
                        tokens.push(Token::Literal(character.into()));
                    }
                }
            }
        }
        sections.iter_mut().for_each(Section::tell_minutes);
        Self { sections }
    }

    pub fn show(&self, value: f64, from_1904: bool) -> String {
        let for_numbers: Vec<&Section> = self
            .sections
            .iter()
            .filter(|section| !section.tokens.contains(&Token::Text))
            .collect();
        let conditional = for_numbers
            .iter()
            .any(|section| section.condition.is_some());
        let index = if conditional {
            for_numbers.iter().position(|section| {
                section
                    .condition
                    .is_none_or(|condition| (condition.holds)(&value, &condition.limit))
            })
        } else {
            match for_numbers.len() {
                0 => None,
                1 => Some(0),
                2 => Some(usize::from(value < 0.0)),
                _ if value == 0.0 => Some(2),
                _ => Some(usize::from(value < 0.0)),
            }
        };
        let Some(index) = index else {
            return general(value);
        };
        let section = for_numbers[index];
        let shown = if section.is_time() {
            section.time(value, from_1904)
        } else {
            // A section for negative numbers says itself how to mark them.
            // Where only its color does, a minus has to.
            let is_marked =
                index > 0 && !(section.colored && section.literals().eq(for_numbers[0].literals()));
            section.number(value, conditional || !is_marked)
        };
        shown.map_or_else(|| general(value), |text| text.trim().to_owned())
    }
}

impl Section {
    /// What stands in brackets: a currency, a condition, time that keeps
    /// counting, or a color or locale.
    fn bracket(&mut self, inside: &str) {
        if let Some(currency) = inside.strip_prefix('$') {
            let symbol = currency.split('-').next().unwrap_or(currency);
            self.tokens.push(Token::Literal(symbol.to_owned()));
            return;
        }
        let comparisons: [(&str, Comparison); 6] = [
            ("<=", f64::le),
            (">=", f64::ge),
            ("<>", f64::ne),
            ("<", f64::lt),
            (">", f64::gt),
            ("=", f64::eq),
        ];
        for (sign, holds) in comparisons {
            if let Some(limit) = inside.strip_prefix(sign) {
                self.condition = limit
                    .trim()
                    .parse()
                    .ok()
                    .map(|limit| Condition { holds, limit });
                return;
            }
        }
        let mut letters = inside.chars();
        if let Some(first) = letters.next()
            && letters.all(|letter| letter.eq_ignore_ascii_case(&first))
            && let Some(unit) = match unit(first) {
                Some(Unit::Month) => Some(Unit::Minute),
                unit => unit.filter(|unit| matches!(unit, Unit::Hour | Unit::Second)),
            }
        {
            self.tokens.push(Token::Elapsed(unit, inside.len()));
            return;
        }
        self.colored = true;
    }

    /// The text around the number, except for blanks.
    fn literals(&self) -> impl Iterator<Item = &str> {
        self.tokens.iter().filter_map(|token| match token {
            Token::Literal(text) => Some(text.trim()).filter(|text| !text.is_empty()),
            _ => None,
        })
    }

    /// `m` stands for minutes after an hour or before a second, and for the
    /// month anywhere else.
    fn tell_minutes(&mut self) {
        let unit_of = |token: &Token| match token {
            Token::Time(unit, _) | Token::Elapsed(unit, _) => Some(*unit),
            _ => None,
        };
        let mut previous = None;
        for index in 0..self.tokens.len() {
            let (before, after) = self.tokens.split_at_mut(index + 1);
            let token = &mut before[index];
            if let Token::Time(unit @ Unit::Month, 1..=2) = token
                && (previous == Some(Unit::Hour)
                    || after.iter().find_map(unit_of) == Some(Unit::Second))
            {
                *unit = Unit::Minute;
            }
            previous = unit_of(token).or(previous);
        }
    }

    fn is_time(&self) -> bool {
        self.tokens.iter().any(|token| {
            matches!(
                token,
                Token::Time(..) | Token::Elapsed(..) | Token::HalfDay { .. }
            )
        })
    }

    /// `value` as a date or time, or `None` when it is neither.
    fn time(&self, value: f64, from_1904: bool) -> Option<String> {
        if value < 0.0 {
            return None;
        }
        // Digits are parts of a second.
        let digits = self
            .tokens
            .iter()
            .filter(|token| matches!(token, Token::Digit(_)));
        let decimals = digits.count().min(3);
        let scale = 10_u64.pow(decimals as u32);
        // The nearest moment that shows, since most have no exact number.
        let ticks = (value * (SECONDS_PER_DAY * scale) as f64).round() as u64;
        let seconds = ticks / scale;
        let days = seconds / SECONDS_PER_DAY;
        let date = Date::from_days(days + if from_1904 { DAYS_TO_1904 } else { 0 })?;
        let hour = seconds / 3600 % 24;
        let in_halves = self
            .tokens
            .iter()
            .any(|token| matches!(token, Token::HalfDay { .. }));

        let mut out = String::new();
        let mut decimals_left = decimals;
        for token in &self.tokens {
            let text = match token {
                Token::Literal(text) => text,
                Token::Point => ".",
                Token::Comma => ",",
                Token::HalfDay { short: false } if hour < 12 => "AM",
                Token::HalfDay { short: false } => "PM",
                Token::HalfDay { short: true } if hour < 12 => "A",
                Token::HalfDay { short: true } => "P",
                Token::Time(Unit::Month, 3) => &date.month_name()[..3],
                Token::Time(Unit::Month, 4) => date.month_name(),
                Token::Time(Unit::Month, 5..) => &date.month_name()[..1],
                Token::Time(Unit::Day, 3) => &date.weekday_name()[..3],
                Token::Time(Unit::Day, 4..) => date.weekday_name(),
                _ => "",
            };
            out.push_str(text);
            let (number, width) = match token {
                Token::Digit(_) if decimals_left > 0 => {
                    decimals_left -= 1;
                    let place = 10_u64.pow(decimals_left as u32);
                    (ticks % scale / place % 10, 1)
                }
                Token::Time(Unit::Month | Unit::Day, 3..) => continue,
                Token::Time(Unit::Year, 1..=2) => (date.year % 100, 2),
                Token::Time(Unit::Year, _) => (date.year, 4),
                Token::Time(Unit::Month, width) => (date.month.into(), *width),
                Token::Time(Unit::Day, width) => (date.day, *width),
                Token::Time(Unit::Hour, width) if in_halves => ((hour + 11) % 12 + 1, *width),
                Token::Time(Unit::Hour, width) => (hour, *width),
                Token::Time(Unit::Minute, width) => (seconds / 60 % 60, *width),
                Token::Time(Unit::Second, width) => (seconds % 60, *width),
                Token::Elapsed(Unit::Hour, width) => (seconds / 3600, *width),
                Token::Elapsed(Unit::Minute, width) => (seconds / 60, *width),
                Token::Elapsed(_, width) => (seconds, *width),
                _ => continue,
            };
            let _ = write!(out, "{number:0width$}");
        }
        Some(out)
    }

    /// `value` in the digits this section has places for. `None` for a
    /// fraction. `signed` puts a minus before a negative number.
    fn number(&self, value: f64, signed: bool) -> Option<String> {
        let sign = if signed && value < 0.0 { "-" } else { "" };
        if self.tokens.contains(&Token::General) {
            let mut out = sign.to_owned();
            for token in &self.tokens {
                match token {
                    Token::General => out.push_str(&general(value.abs())),
                    token => push_literal(&mut out, token),
                }
            }
            return Some(out);
        }
        let is_digit = |token: &Token| matches!(token, Token::Digit(_));
        let count = |tokens: &[Token]| tokens.iter().filter(|token| is_digit(token)).count();
        let end = self
            .tokens
            .iter()
            .position(|token| matches!(token, Token::Exponent { .. }))
            .unwrap_or(self.tokens.len());
        let (mantissa, exponent) = self.tokens.split_at(end);
        let point = mantissa
            .iter()
            .position(|token| *token == Token::Point)
            .unwrap_or(mantissa.len());
        let (whole, decimals) = mantissa.split_at(point);
        let is_fraction = mantissa
            .iter()
            .skip_while(|token| !is_digit(token))
            .any(|token| *token == Token::Literal("/".into()));
        if is_fraction {
            return None;
        }

        // A comma among the places before the point groups them; any other
        // divides by a thousand.
        let last_place = whole.iter().rposition(is_digit).unwrap_or(0);
        let commas = |tokens: &[Token]| tokens.iter().filter(|t| **t == Token::Comma).count();
        let is_grouped = commas(&whole[..last_place]) > 0;
        let thousands = commas(&whole[last_place..]) + commas(decimals);
        let percents = self.tokens.iter().filter(|t| **t == Token::Percent).count();

        let places = count(whole);
        let mut digits = Digits::of(value.abs());
        if !digits.is_zero() {
            digits.point += 2 * percents as i32 - 3 * thousands as i32;
        }
        let mut power = 0;
        if !exponent.is_empty() && !digits.is_zero() {
            // With several places before the point, the exponent moves in
            // steps of as many.
            let step = places.max(1) as i32;
            power = (digits.point - 1).div_euclid(step) * step;
            digits.point -= power;
            digits.round(count(decimals));
            if digits.point > step {
                digits.point -= step;
                power += step;
            }
        } else {
            digits.round(count(decimals));
        }

        let mut out = String::new();
        let leftmost_zero = whole
            .iter()
            .filter(|token| is_digit(token))
            .position(|token| *token == Token::Digit('0'));
        let at_least = leftmost_zero.map_or(0, |position| places - position);
        let mut place = places;
        for token in whole {
            match token {
                Token::Digit(kind) => {
                    // The first place also takes the digits before it.
                    let from = if place == places {
                        digits.point.max(place as i32) as usize
                    } else {
                        place
                    };
                    place -= 1;
                    for position in (place..from).rev() {
                        if (position as i32) < digits.point || position < at_least {
                            out.push(digits.at(position as i32));
                            if is_grouped && position > 0 && position % 3 == 0 {
                                out.push(',');
                            }
                        } else if *kind == '?' {
                            out.push(' ');
                        }
                    }
                }
                token => push_literal(&mut out, token),
            }
        }
        if places == 0 && point < mantissa.len() {
            (0..digits.point)
                .rev()
                .for_each(|position| out.push(digits.at(position)));
        }
        let shown_decimals = (digits.digits.len() as i32 - digits.point).max(0) as usize;
        let mut decimal = 0;
        for token in decimals {
            match token {
                Token::Point if decimal == 0 => out.push('.'),
                Token::Digit(kind) => {
                    decimal += 1;
                    if decimal <= shown_decimals || *kind == '0' {
                        out.push(digits.at(-(decimal as i32)));
                    } else if *kind == '?' {
                        out.push(' ');
                    }
                }
                token => push_literal(&mut out, token),
            }
        }
        if let Some((Token::Exponent { always_signed }, rest)) = exponent.split_first() {
            out.push('E');
            if power < 0 {
                out.push('-');
            } else if *always_signed {
                out.push('+');
            }
            let width = count(rest);
            let _ = write!(out, "{:0width$}", power.unsigned_abs());
            rest.iter().for_each(|token| push_literal(&mut out, token));
        }
        // Nothing, or what rounds to it, has no sign either.
        let sign = if digits.is_zero() || out.is_empty() {
            ""
        } else {
            sign
        };
        Some(format!("{sign}{}", out.trim_start()))
    }
}

fn push_literal(out: &mut String, token: &Token) {
    match token {
        Token::Literal(text) => out.push_str(text),
        Token::Percent => out.push('%'),
        _ => {}
    }
}

fn unit(letter: char) -> Option<Unit> {
    Some(match letter.to_ascii_lowercase() {
        'y' => Unit::Year,
        'm' => Unit::Month,
        'd' => Unit::Day,
        'h' => Unit::Hour,
        's' => Unit::Second,
        _ => return None,
    })
}

/// A number the way it shows without a format: every digit of a whole
/// number, ten digits of any other, and powers of ten where that would only
/// be a row of zeros.
pub(super) fn general(value: f64) -> String {
    let mut digits = Digits::of(value.abs());
    if digits.is_zero() {
        return "0".into();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let power = digits.point - 1;
    if !(-4..15).contains(&power) {
        digits.point = 1;
        digits.round(5);
        // Rounding 9.999999 makes it 10.
        let power = power + digits.point - 1;
        digits.point = 1;
        let power_sign = if power < 0 { '-' } else { '+' };
        return format!("{sign}{}E{power_sign}{:02}", digits.plain(), power.abs());
    }
    digits.round((10 - digits.point.max(1)).max(0) as usize);
    format!("{sign}{}", digits.plain())
}

/// A number in the 15 decimal digits a spreadsheet keeps. Rounding these
/// gives what the author expects: 1.005 becomes 1.01, although the number
/// stored for it is slightly less.
struct Digits {
    /// Without zeros at either end, so none at all for zero.
    digits: Vec<u8>,
    /// How many of them stand before the point. Negative for numbers with
    /// zeros right after it.
    point: i32,
}

impl Digits {
    fn of(value: f64) -> Self {
        let text = format!("{value:.14e}");
        let (digits, power) = text.split_once('e').unwrap_or((&text, "0"));
        let mut digits = Self {
            digits: digits
                .bytes()
                .filter(u8::is_ascii_digit)
                .map(|digit| digit - b'0')
                .collect(),
            point: power.parse::<i32>().unwrap_or(0) + 1,
        };
        digits.trim();
        digits
    }

    fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    fn trim(&mut self) {
        while self.digits.last() == Some(&0) {
            self.digits.pop();
        }
        if self.is_zero() {
            self.point = 0;
        }
    }

    /// Keeps this many decimals, with a half going up.
    fn round(&mut self, decimals: usize) {
        let keep = self.point + decimals as i32;
        if keep < 0 {
            self.digits.clear();
        } else if let Some(next) = self.digits.get(keep as usize) {
            let goes_up = *next >= 5;
            self.digits.truncate(keep as usize);
            if goes_up {
                while self.digits.last() == Some(&9) {
                    self.digits.pop();
                }
                match self.digits.last_mut() {
                    Some(last) => *last += 1,
                    None => {
                        self.digits.push(1);
                        self.point += 1;
                    }
                }
            }
        }
        self.trim();
    }

    /// The digit worth ten to the power of `position`.
    fn at(&self, position: i32) -> char {
        let index = usize::try_from(self.point - 1 - position).ok();
        let digit = index.and_then(|index| self.digits.get(index));
        char::from(b'0' + digit.copied().unwrap_or(0))
    }

    fn plain(&self) -> String {
        let last = self.point - self.digits.len() as i32;
        let mut out = String::new();
        for position in (last.min(0)..self.point.max(1)).rev() {
            out.push(self.at(position));
            if position == 0 && last < 0 {
                out.push('.');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(code: &str, cases: &[(f64, &str)]) {
        let format = NumberFormat::parse(code);
        for (value, shown) in cases {
            assert_eq!(format.show(*value, false), *shown, "{value} as {code}");
        }
    }

    #[test]
    fn numbers_without_a_format_show_what_was_typed() {
        check(
            "General",
            &[
                (0.0, "0"),
                (42.0, "42"),
                (-1.5, "-1.5"),
                (0.1 + 0.2, "0.3"),
                (123_456_789_012_345.0, "123456789012345"),
                (1e15, "1E+15"),
                (-1.234_567_89e20, "-1.23457E+20"),
                (0.0001, "0.0001"),
                (0.000_012_345, "1.2345E-05"),
                (9.999_999_9e-6, "1E-05"),
                (1.0 / 3.0, "0.333333333"),
                (1_234.567_890_12, "1234.56789"),
            ],
        );
        check("", &[(7.25, "7.25")]);
        check("@", &[(7.25, "7.25")]);
        check("\"about \"General\" kg\"", &[(-7.25, "-about 7.25 kg")]);
    }

    #[test]
    fn places_round_group_and_pad() {
        check("0", &[(0.5, "1"), (-0.4, "0"), (1e16, "10000000000000000")]);
        check(
            "0.00",
            &[
                (1.005, "1.01"),
                (-1.005, "-1.01"),
                (2.0, "2.00"),
                (9.995, "10.00"),
            ],
        );
        check(
            "#,##0",
            &[(1_234_567.0, "1,234,567"), (999.5, "1,000"), (0.0, "0")],
        );
        check("#,##0.00", &[(1234.5, "1,234.50"), (-1234.5, "-1,234.50")]);
        check("#,###", &[(0.0, ""), (12.0, "12")]);
        check("0,000", &[(5.0, "0,005")]);
        check("00000", &[(1234.0, "01234")]);
        check("0.0##", &[(1.0, "1.0"), (1.2345, "1.235"), (1.25, "1.25")]);
        check("#.##", &[(0.5, ".5"), (12.0, "12.")]);
        check(".00", &[(12.5, "12.50")]);
        check("000-00-0000", &[(123_456_789.0, "123-45-6789")]);
    }

    #[test]
    fn percents_thousands_and_powers_scale() {
        check("0%", &[(0.256, "26%"), (-0.05, "-5%"), (1.0, "100%")]);
        check("0.0%", &[(0.0005, "0.1%")]);
        check("#,##0,", &[(1_234_567.0, "1,235")]);
        check("0.0,,\"M\"", &[(12_345_678.0, "12.3M")]);
        check(
            "0.00E+00",
            &[
                (12_345.0, "1.23E+04"),
                (0.000_123, "1.23E-04"),
                (0.0, "0.00E+00"),
            ],
        );
        check("0.0E-0", &[(9_999.0, "1.0E4")]);
        check("##0.0E+0", &[(12_345.0, "12.3E+3"), (999_960.0, "1.0E+6")]);
    }

    #[test]
    fn sections_split_by_sign_or_by_their_own_condition() {
        check(
            "0.0;(0.0);\"none\"",
            &[(1.0, "1.0"), (-1.0, "(1.0)"), (0.0, "none")],
        );
        check("0;-0;;@", &[(3.0, "3"), (-3.0, "-3"), (0.0, "")]);
        check(";;;", &[(3.0, ""), (-3.0, ""), (0.0, "")]);
        check(
            "[Red][<0]0.0;[>=100]#,##0;0.00",
            &[(-2.0, "-2.0"), (1500.0, "1,500"), (5.0, "5.00")],
        );
        check(
            "[=1]0\" day\";0\" days\"",
            &[(1.0, "1 day"), (2.0, "2 days")],
        );
        // A minus takes the place of a color, unless something else marks it.
        check("0.00;[Red]0.00", &[(1.0, "1.00"), (-1.0, "-1.00")]);
        check("$#,##0_);[Red]$#,##0", &[(-1_500.0, "-$1,500")]);
        check("▲0%;[Red]▼0%", &[(0.05, "▲5%"), (-0.05, "▼5%")]);
        check("0;0", &[(-3.0, "3")]);
        check("0;[Red]", &[(-3.0, "")]);
        // Letters that belong to dates elsewhere.
        check("0.0 bar", &[(2.5, "2.5 bar")]);
        check("0 kg", &[(70.0, "70 kg")]);
        let accounting = r#"_($* #,##0.00_);_($* \(#,##0.00\);_($* "-"??_);_(@_)"#;
        check(
            accounting,
            &[(1234.5, "$1,234.50"), (-1234.5, "$(1,234.50)"), (0.0, "$-")],
        );
    }

    #[test]
    fn currencies_and_other_text_stay_in_place() {
        check("[$€-407] #,##0.00", &[(1234.5, "€ 1,234.50")]);
        check("[$-409]0.0", &[(1.0, "1.0")]);
        check("\\~0\\!", &[(5.0, "~5!")]);
        check("0\" kg\"", &[(5.0, "5 kg")]);
        check("# ?/?", &[(0.5, "0.5")]);
    }

    #[test]
    fn dates_and_times() {
        // 2024-02-29, a Thursday, at 14:05:09.5
        let moment = 45_351.0 + (14.0 * 3600.0 + 5.0 * 60.0 + 9.5) / 86_400.0;
        for (code, shown) in [
            ("yyyy-mm-dd", "2024-02-29"),
            ("m/d/yy", "2/29/24"),
            ("dddd, mmmm d, yyyy", "Thursday, February 29, 2024"),
            ("ddd d mmm", "Thu 29 Feb"),
            ("mmmmm", "F"),
            ("[$-409]d-mmm-yy;@", "29-Feb-24"),
            ("yyyy-mm-dd hh:mm:ss", "2024-02-29 14:05:10"),
            ("h:mm AM/PM", "2:05 PM"),
            ("hh:mm a/p", "02:05 P"),
            ("mm:ss.0", "05:09.5"),
            ("yyyy\"年\"m\"月\"d\"日\"", "2024年2月29日"),
            ("yyyy/m/d(aaa)", "2024/2/29(Thu)"),
            ("[$-411]ggge\"年\"m\"月\"d\"日\"", "2024年2月29日"),
            ("[$-41E]d mmmm bbbb", "29 February 2024"),
            ("dd\\.mm\\.yyyy", "29.02.2024"),
        ] {
            check(code, &[(moment, shown)]);
        }
        check("[h]:mm", &[(1.5, "36:00")]);
        check("[mm]:ss", &[(1.0 / 24.0, "60:00")]);
        check("h:mm", &[(0.0, "0:00"), (0.999_999_9, "0:00")]);
        check("h AM/PM", &[(0.0, "12 AM"), (0.5, "12 PM")]);
    }

    #[test]
    fn days_that_are_no_date_show_as_numbers() {
        check(
            "yyyy-mm-dd",
            &[(-1.0, "-1"), (3_000_000.0, "3000000"), (1e300, "1E+300")],
        );
        let format = NumberFormat::parse("yyyy-mm-dd");
        assert_eq!(format.show(0.0, true), "1904-01-01");
    }

    #[test]
    fn broken_formats_still_show_something() {
        for code in [
            "\"",
            "\\",
            "[",
            "_",
            "*",
            "[>",
            "[$",
            "E+",
            ";;;;;;",
            "0E+",
            "é[ü]\"ß",
        ] {
            NumberFormat::parse(code).show(-12.5, false);
        }
        check(&"0".repeat(5_000), &[(1.5, "1.5")]);
    }
}
