//! Finds the text a person would not want on a shared screen: credentials,
//! email addresses, IP addresses and money amounts.
//!
//! [`find`] is pure: text in, byte ranges out. It knows formats, never actual
//! values, so it can run on anything that is about to be drawn.
//!
//! It favours precision. What it misses stays visible, as it would without
//! it. What it matches wrongly hides ordinary text, so `tests/ordinary.rs`
//! lists what it must leave alone. Filters that remove secrets before text is
//! stored or logged want the opposite and stay with what they protect.

mod assignment;
mod email;
mod ip;
mod money;
mod pasted;
mod private_key;
mod run;
mod token;

use std::ops::Range;

pub use pasted::{Key, Part, split};

/// What a [`Match`] holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A key, token, password or private key.
    Credential,
    Email,
    IpAddress,
    Money,
}

/// One sensitive part of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Byte range, on character boundaries.
    pub range: Range<usize>,
    pub kind: Kind,
}

/// Every sensitive part of `text`, in order. Ranges never overlap and never
/// cross a line break: a private key is one range per line.
pub fn find(text: &str) -> Vec<Match> {
    Lines::default().read(text)
}

/// Reads a text piece by piece, for views that draw it line by line. Only a
/// private key goes on from one line to the next.
#[derive(Debug, Clone, Default)]
pub struct Lines {
    key: private_key::Block,
}

impl Lines {
    /// Start below `above`, given nearest line first. A list that draws only
    /// the rows on screen passes the rows over its first one. Reading stops
    /// at the first line that cannot be inside a private key.
    pub fn below<S: AsRef<str>>(above: impl IntoIterator<Item = S>) -> Self {
        Self {
            key: private_key::Block::below(above),
        }
    }

    /// The sensitive parts of what comes next: one whole line or more.
    pub fn read(&mut self, text: &str) -> Vec<Match> {
        let mut found = Vec::new();
        let mut start = 0;
        for line in text.split('\n') {
            found.extend(self.read_line(line).into_iter().map(|part| Match {
                range: start + part.range.start..start + part.range.end,
                kind: part.kind,
            }));
            start += line.len() + 1;
        }
        found
    }

    /// The sensitive parts of each row of one line that is cut into rows,
    /// where a row alone may show only the middle of a key.
    pub fn read_rows<S: AsRef<str>>(&mut self, rows: &[S]) -> Vec<Vec<Match>> {
        let line: String = rows.iter().map(AsRef::as_ref).collect();
        let found = self.read_line(&line);
        let mut end = 0;
        rows.iter()
            .map(|row| {
                let start = end;
                end += row.as_ref().len();
                let in_row = found.iter().filter_map(|part| {
                    let from = part.range.start.max(start);
                    let to = part.range.end.min(end);
                    (from < to).then(|| Match {
                        range: from - start..to - start,
                        kind: part.kind,
                    })
                });
                in_row.collect()
            })
            .collect()
    }

    fn read_line(&mut self, line: &str) -> Vec<Match> {
        let mut found = Vec::new();
        let key = self.key.read(line).unwrap_or(line.len()..line.len());
        scan(line, 0..key.start, &mut found);
        if !key.is_empty() {
            found.push(Match {
                range: key.clone(),
                kind: Kind::Credential,
            });
        }
        scan(line, key.end..line.len(), &mut found);
        found
    }
}

/// Everything in `within` that needs no other line.
fn scan(line: &str, within: Range<usize>, found: &mut Vec<Match>) {
    let mut at = within.start;
    // Where text that is not in a match yet starts.
    let mut free = within.start;
    while at < within.end {
        if let Some(part) = look(line, at, free) {
            free = part.range.end;
            at = free;
            found.push(part);
        } else if run::word(line.as_bytes()[at]) {
            // Nothing starts in the middle of a word.
            at = run::end(line, at, run::word);
        } else {
            at += 1;
        }
    }
}

/// The match that byte `at` starts or gives away. It takes nothing before
/// `free`.
fn look(line: &str, at: usize, free: usize) -> Option<Match> {
    let byte = line.as_bytes()[at];
    let of = |kind| move |range| Match { range, kind };
    if byte == b'@' {
        return email::around(line, at, free).map(of(Kind::Email));
    }
    if matches!(byte, b'=' | b':') {
        return assignment::value(line, at);
    }
    if run::starts_word(line, at) {
        let credential = token::at(line, at).or_else(|| assignment::flag_value(line, at));
        if let Some(range) = credential {
            return Some(of(Kind::Credential)(range));
        }
        if let Some(range) = ip::at(line, at) {
            return Some(of(Kind::IpAddress)(range));
        }
    }
    money::at(line, at).map(of(Kind::Money))
}
