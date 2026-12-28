//! What is between `-----BEGIN … PRIVATE KEY-----` and its end marker. Lines
//! of a certificate or a public key look the same, so only the marker above
//! them tells. The markers stay: they say what is hidden, and code names them.

use crate::run;
use std::ops::Range;

/// The longest key followed upwards, in lines. A 16384-bit one has 205.
const LONGEST: usize = 256;
/// Fewer characters below the marker may be code, such as `return;`.
const FIRST_LINE: usize = 12;

/// Where the last line left off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Block {
    #[default]
    Outside,
    /// Behind the begin marker, before any key.
    Opened,
    Inside,
}

impl Block {
    /// The state below `above`, given nearest line first.
    pub(crate) fn below<S: AsRef<str>>(above: impl IntoIterator<Item = S>) -> Self {
        let mut longest = 0;
        for line in above.into_iter().take(LONGEST) {
            let line = line.as_ref();
            if marker(line, "BEGIN").is_some() {
                let mut block = Self::Outside;
                block.read(line);
                return match block {
                    Self::Opened if longest >= FIRST_LINE => Self::Inside,
                    block => block,
                };
            }
            let Some(key) = key(line) else {
                return Self::Outside;
            };
            longest = longest.max(key.len());
        }
        Self::Outside
    }

    /// The part of the next line that belongs to a key.
    pub(crate) fn read(&mut self, line: &str) -> Option<Range<usize>> {
        if let Some(begin) = marker(line, "BEGIN") {
            // JSON keeps the whole block in one string: `…-----\nMIIE…`.
            let rest = &line[begin.end..];
            let end = marker(rest, "END").map(|end| begin.end + end.start);
            *self = if end.is_some() {
                Self::Outside
            } else {
                Self::Opened
            };
            let range = begin.end..end.unwrap_or(line.trim_end().len());
            let long = longest_run(&line[range.clone()]) >= FIRST_LINE;
            return long.then_some(range);
        }
        if *self == Self::Outside {
            return None;
        }
        match key(line).filter(|_| marker(line, "END").is_none()) {
            Some(key) if key.len() >= FIRST_LINE || *self == Self::Inside => {
                *self = Self::Inside;
                Some(key)
            }
            // A header or a blank line may go before the key.
            Some(key) if key.is_empty() => None,
            _ => {
                *self = Self::Outside;
                None
            }
        }
    }
}

/// Where `-----BEGIN … PRIVATE KEY-----`, or its `END`, is. PGP writes
/// `PRIVATE KEY BLOCK`.
fn marker(line: &str, side: &str) -> Option<Range<usize>> {
    const DASHES: &str = "-----";
    let label = line
        .match_indices(DASHES)
        .map(|(at, _)| at + DASHES.len())
        .find(|label| line[*label..].starts_with(side))?;
    let length = line[label..].find(DASHES)?;
    line[label..label + length]
        .contains("PRIVATE KEY")
        .then_some(label - DASHES.len()..label + length + DASHES.len())
}

fn base64(byte: u8) -> bool {
    run::alphanumeric(byte) || matches!(byte, b'+' | b'/' | b'=')
}

fn longest_run(text: &str) -> usize {
    let runs = text.split(|c: char| !c.is_ascii() || !base64(c as u8));
    runs.map(str::len).max().unwrap_or(0)
}

/// The key characters of a line that can be inside a block. In code, quotes
/// and joins surround them. Empty for a blank line and for a header such as
/// `Proc-Type: 4,ENCRYPTED`; `None` for any other line.
fn key(line: &str) -> Option<Range<usize>> {
    let around = |c: char| c.is_whitespace() || "\"'`,;+-|>#*".contains(c);
    let start = line.len() - line.trim_start_matches(around).len();
    let text = line[start..].trim_end_matches(around);
    let text = text.strip_suffix("\\n").unwrap_or(text);
    // A key may start or end with a `+` of its own.
    let start = run::start(line, start, base64);
    let text = &line[start..run::end(line, start + text.len(), base64)];
    let header = text.split_once(": ").is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')
    });
    if header {
        return Some(start..start);
    }
    text.bytes()
        .all(base64)
        .then_some(start..start + text.len())
}
