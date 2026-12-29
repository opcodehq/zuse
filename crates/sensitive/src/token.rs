//! Credentials that give themselves away: tokens with a prefix of their own,
//! JSON web tokens and bearer credentials.

use crate::run::{self, alphanumeric, url_safe};
use std::ops::Range;

/// A token format: a prefix, then characters `body` accepts.
struct Format {
    prefix: &'static str,
    body: fn(u8) -> bool,
    /// How many characters tell a token from a name that starts the same way.
    least: usize,
    /// Nothing else starts with the prefix, so any part of a token counts
    /// where the text breaks off: a key being typed, streamed or cut short.
    unmistakable: bool,
}

/// A prefix only this token has.
const fn own(prefix: &'static str) -> Format {
    Format {
        prefix,
        body: url_safe,
        least: 10,
        unmistakable: true,
    }
}

/// A prefix that names start with too: `sk-circle`, `npm_config_cache`,
/// `pk_test_orders`.
const fn shared(prefix: &'static str, body: fn(u8) -> bool, least: usize) -> Format {
    Format {
        prefix,
        body,
        least,
        unmistakable: false,
    }
}

fn upper_alphanumeric(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte.is_ascii_digit()
}

/// The first format that fits a word decides, so a longer prefix goes before
/// a shorter one that starts it.
const FORMATS: &[Format] = &[
    // AI providers.
    own("sk-ant-api03-"),
    own("sk-ant-oat01-"),
    own("sk-ant-"),
    own("sk-proj-"),
    own("sk-svcacct-"),
    own("sk-admin-"),
    own("sk-or-v1-"),
    own("sk-kimi-"),
    shared("sk-", alphanumeric, 20),
    shared("gsk_", alphanumeric, 20),
    shared("xai-", alphanumeric, 20),
    shared("pplx-", alphanumeric, 20),
    shared("nvapi-", url_safe, 30),
    shared("r8_", alphanumeric, 20),
    shared("hf_", alphanumeric, 20),
    // Code hosts and package registries.
    own("ghp_"),
    own("gho_"),
    own("ghu_"),
    own("ghs_"),
    own("ghr_"),
    own("github_pat_"),
    own("glpat-"),
    own("gldt-"),
    own("glrt-"),
    own("glcbt-"),
    own("glptt-"),
    own("gloas-"),
    own("glagent-"),
    shared("npm_", alphanumeric, 20),
    // Slack.
    own("xoxb-"),
    own("xoxp-"),
    own("xoxa-"),
    own("xoxs-"),
    own("xoxe-"),
    own("xoxr-"),
    own("xoxe.xoxb-"),
    own("xoxe.xoxp-"),
    own("xapp-1-"),
    // Whoever has the address of a webhook can post to it.
    Format {
        least: 8,
        ..own("hooks.slack.com/services/")
    },
    // AWS and Google.
    shared("AKIA", upper_alphanumeric, 16),
    shared("ASIA", upper_alphanumeric, 16),
    shared("ABSK", alphanumeric, 20),
    shared("bedrock-api-key-", alphanumeric, 20),
    shared("AIza", url_safe, 30),
    own("AQ.Ab"),
    own("ya29."),
    own("GOCSPX-"),
    // A 1Password service account.
    own("ops_eyJ"),
    // Stripe.
    shared("sk_live_", alphanumeric, 10),
    shared("sk_test_", alphanumeric, 10),
    shared("rk_live_", alphanumeric, 10),
    shared("rk_test_", alphanumeric, 10),
    shared("pk_live_", alphanumeric, 10),
    shared("pk_test_", alphanumeric, 10),
    shared("whsec_", alphanumeric, 10),
];

/// The credential that starts at `at`, the start of a word.
pub(crate) fn at(line: &str, at: usize) -> Option<Range<usize>> {
    prefixed(line, at)
        .or_else(|| web_token(line, at))
        .or_else(|| bearer(line, at))
}

fn prefixed(line: &str, at: usize) -> Option<Range<usize>> {
    let word = &line.as_bytes()[at..];
    let format = FORMATS.iter().find(|format| {
        let prefix = format.prefix.as_bytes();
        // Most words differ in the first letter.
        prefix[0] == word[0] && word.starts_with(prefix)
    })?;
    let start = at + format.prefix.len();
    let mut end = run::end(line, start, url_safe);
    let mut shown = end - start;
    let dots = ["...", "…"]
        .iter()
        .find(|dots| line[end..].starts_with(**dots));
    if let Some(dots) = dots {
        // "sk-ant-api03-x1…Qz9A" shows parts of a key, "sk-ant-..." none.
        let tail = end + dots.len();
        end = run::end(line, tail, url_safe);
        shown += end - tail;
    }
    let long_enough = run::end(line, start, format.body) - start >= format.least;
    let breaks_off = shown > 0 && (dots.is_some() || end == line.len());
    (long_enough || format.unmistakable && breaks_off).then(|| at..credential_end(line, end))
}

/// Where the credential around `at` ends. A dot behind it ends a sentence.
fn credential_end(line: &str, at: usize) -> usize {
    let end = run::end(line, at, run::credential);
    at + line[at..end].trim_end_matches('.').len()
}

/// Where the credential that starts at `at`, behind a scheme such as `Bearer`,
/// ends. An id may come first: `12|a1B2…`, `id:secret`.
pub(crate) fn end_behind_scheme(line: &str, at: usize) -> usize {
    let end = run::end(line, at, |byte| {
        run::credential(byte) || matches!(byte, b':' | b'|')
    });
    at + line[at..end].trim_end_matches(['.', ':', '|']).len()
}

/// `header.payload.signature`, each part base64url. The header is a JSON
/// object, so it starts with an encoded `{"`.
fn web_token(line: &str, at: usize) -> Option<Range<usize>> {
    if !line[at..].starts_with("eyJ") {
        return None;
    }
    let token = &line[at..credential_end(line, at)];
    let mut parts = token.split('.');
    let (header, payload) = (parts.next()?, parts.next()?);
    (header.len() >= 10 && payload.len() >= 10).then_some(at..at + token.len())
}

/// The credential after `Bearer`.
fn bearer(line: &str, at: usize) -> Option<Range<usize>> {
    const SCHEME: &str = "bearer ";
    let scheme = line.get(at..at + SCHEME.len())?;
    if !scheme.eq_ignore_ascii_case(SCHEME) {
        return None;
    }
    let start = at + SCHEME.len();
    let value = &line[start..end_behind_scheme(line, start)];
    // "Bearer authentication" and "Bearer YOUR_API_KEY" name no credential, and
    // "Bearer op://vault/item/field" says where one is.
    let digit = value.bytes().any(|byte| byte.is_ascii_digit());
    let credential = value.len() >= 8 && digit && !value.contains("://");
    credential.then_some(start..start + value.len())
}
