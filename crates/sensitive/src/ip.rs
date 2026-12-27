//! IP addresses that say where a computer is. Loopback, unspecified and mask
//! addresses are the same everywhere and stay.

use crate::run;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;

/// The address that starts at `at`, the start of a word.
pub(crate) fn at(line: &str, at: usize) -> Option<Range<usize>> {
    v4(line, at).or_else(|| v6(line, at))
}

fn v4(line: &str, at: usize) -> Option<Range<usize>> {
    let end = run::end(line, at, |byte| byte.is_ascii_digit() || byte == b'.');
    let text = line[at..end].trim_end_matches('.');
    let address: Ipv4Addr = text.parse().ok()?;
    let end = at + text.len();
    let inside_name = run::before(line, at) == Some(b'.') || continues(line, end);
    let [first, second, rest @ ..] = address.octets();
    let everywhere = address.is_loopback() || first == 0 || first == 255;
    // `1.4.99.1` is a version and `2.5.29.15` an object identifier, as nearly
    // everything that starts so small. `10.0.0.0/8` is a network.
    let version = first < 10 && second < 10
        || second == 0 && rest == [0, 0]
        || follows_version(line, at);
    // An SVG path joins numbers: `1.5 3.18.75.75 0 0 1` draws an arc.
    let arc = matches!(
        &line.as_bytes()[end..],
        [b' ', b'0', b' ', b'0' | b'1', b' ', ..]
    );
    (!inside_name && !everywhere && !version && !arc).then_some(at..end)
}

/// Whether a name goes on at `end`, as in `10.2.1.4-beta` or `10.2.1.4.tar`.
fn continues(line: &str, end: usize) -> bool {
    let letter = |c: char| c.is_alphabetic() || c == '_';
    line[end..].starts_with(letter)
        || line[end..]
            .strip_prefix(['-', '.'])
            .is_some_and(|rest| rest.starts_with(letter))
}

/// Whether the text before `at` calls what follows a version:
/// `AssemblyVersion("10.2.1.4")`, `Chrome/131.0.6778.86`.
fn follows_version(line: &str, at: usize) -> bool {
    let before = &line[..at];
    if let Some(product) = before.strip_suffix('/') {
        return product.ends_with(|c: char| c.is_ascii_alphanumeric());
    }
    let named = before.trim_end_matches(|c: char| !c.is_alphanumeric());
    let word = run::start(named, named.len(), run::alphanumeric);
    let word = named[word..].to_ascii_lowercase();
    ["version", "ver", "release", "build"]
        .iter()
        .any(|name| word.ends_with(name))
}

fn v6(line: &str, at: usize) -> Option<Range<usize>> {
    let end = run::end(line, at, |byte| {
        byte.is_ascii_hexdigit() || matches!(byte, b':' | b'.')
    });
    let text = line[at..end].trim_end_matches('.');
    let address: Ipv6Addr = text.parse().ok()?;
    let end = at + text.len();
    let inside_name =
        matches!(run::before(line, at), Some(b':' | b'.')) || continues(line, end);
    let [first, rest @ ..] = address.segments();
    // Global, local to a site or local to a link. Paths such as `f32::add`
    // read as addresses too, but never in these ranges.
    let assigned = first & 0xe000 == 0x2000 || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80;
    (assigned && !inside_name && rest != [0; 7]).then_some(at..end)
}
