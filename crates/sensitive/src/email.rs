//! Email addresses.

use crate::run;
use std::ops::Range;

/// What stands before an `@` without naming a person: the user of a Git
/// remote, mailboxes nobody reads and the labels of Kotlin.
const NOBODY: &[&str] = &["git", "noreply", "no-reply", "this", "super", "return"];

/// The address around the `@` at `at`, using nothing before `free`.
pub(crate) fn around(line: &str, at: usize, free: usize) -> Option<Range<usize>> {
    // Addresses shown shortened ("j•••@example.com") still name the domain.
    let mailbox = line[free..at]
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || "._%+-•*".contains(c)))
        .next()?
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric());
    if mailbox.is_empty() || NOBODY.contains(&mailbox) || is_url_login(&line[..at]) {
        return None;
    }
    let end = run::end(line, at + 1, |byte| {
        run::alphanumeric(byte) || matches!(byte, b'-' | b'.')
    });
    let domain = line[at + 1..end].trim_end_matches(['.', '-']);
    is_domain(domain).then(|| at - mailbox.len()..at + 1 + domain.len())
}

/// Whether `before` an `@` is the login of a URL: `ssh://deploy`.
fn is_url_login(before: &str) -> bool {
    let word = before.rsplit(char::is_whitespace).next().unwrap_or(before);
    word.rsplit_once("://")
        .is_some_and(|(_, login)| !login.contains('/'))
}

fn is_domain(domain: &str) -> bool {
    let Some((host, top)) = domain.rsplit_once('.') else {
        return false;
    };
    let named = top.len() >= 2 && top.bytes().all(|byte| byte.is_ascii_alphabetic());
    // `icon@2x.png`, `left-pad@1.3.0.patch` and `user@1000.service` go on
    // with a number. So do a few mail providers (`163.com`).
    let number = host.starts_with(|c: char| c.is_ascii_digit())
        && host
            .trim_end_matches('x')
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
    named && host.split('.').all(|label| !label.is_empty()) && (!number || top == "com")
}
