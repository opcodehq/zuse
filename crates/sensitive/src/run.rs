//! Runs of ASCII bytes around a position. Every edge they return is next to
//! an ASCII byte or an end of the text, so it is a character boundary.

/// The end of the run of bytes that `wanted` accepts from `at` on.
pub(crate) fn end(text: &str, at: usize, wanted: impl Fn(u8) -> bool) -> usize {
    let run = text.as_bytes()[at..]
        .iter()
        .take_while(|byte| wanted(**byte));
    at + run.count()
}

/// The start of the run of bytes that `wanted` accepts just before `at`.
pub(crate) fn start(text: &str, at: usize, wanted: impl Fn(u8) -> bool) -> usize {
    let run = text.as_bytes()[..at].iter().rev();
    at - run.take_while(|byte| wanted(**byte)).count()
}

/// The byte before `at`.
pub(crate) fn before(text: &str, at: usize) -> Option<u8> {
    at.checked_sub(1).map(|at| text.as_bytes()[at])
}

pub(crate) fn alphanumeric(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

pub(crate) fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The characters of base64url and of most tokens.
pub(crate) fn url_safe(byte: u8) -> bool {
    word(byte) || byte == b'-'
}

/// The characters of a credential that is not a single word: dots join the
/// parts of newer tokens, and base64 has `+`, `/` and `=`.
pub(crate) fn credential(byte: u8) -> bool {
    url_safe(byte) || matches!(byte, b'.' | b'~' | b'+' | b'/' | b'=')
}

/// Whether a word, or an option such as `--token`, starts at `at`. The sign
/// that a patch puts before a removed line belongs to no word.
pub(crate) fn starts_word(text: &str, at: usize) -> bool {
    url_safe(text.as_bytes()[at])
        && (!before(text, at).is_some_and(url_safe) || at == 1 && text.starts_with('-'))
}
