//! What a failed `recover` run reports: its full error chain for the helper
//! log, with anything secret removed, and a short code for the status
//! directory's `failed` marker.
use super::transport::TransportError;

/// A failed recovery run, ready to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// A short machine-readable code, when one is known.
    pub code: Option<String>,
    /// The full error chain with secrets redacted.
    pub message: String,
}
impl Failure {
    /// Describe `error`. `config` is the raw helper config: its capability
    /// token and archive key are redacted wherever they appear.
    pub fn describe(error: &anyhow::Error, config: &str) -> Self {
        let secrets = config_secrets(config);
        let secrets = secrets.iter().map(String::as_str).collect::<Vec<_>>();
        Self {
            code: failure_code(error),
            message: redact(&format!("{error:#}"), &secrets),
        }
    }
    /// Write the code (one line) to `path` for the launcher to publish.
    pub fn write_code(&self, path: &std::path::Path) -> std::io::Result<()> {
        match &self.code {
            Some(code) => std::fs::write(path, format!("{code}\n")),
            None => Ok(()),
        }
    }
}

/// The values in the helper config that must never be printed.
fn config_secrets(config: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(config) else {
        return vec![];
    };
    ["token", "key"]
        .iter()
        .filter_map(|field| value.get(field).and_then(|v| v.as_str()))
        .filter(|secret| secret.len() >= 8)
        .map(str::to_owned)
        .collect()
}

/// A short code (`recovery_source_changed`, `recovery_transport_rejected:503`).
fn is_code(text: &str) -> bool {
    // Every code is snake_case; a lone lowercase word is prose.
    (3..=96).contains(&text.len())
        && text.contains('_')
        && text.as_bytes()[0].is_ascii_lowercase()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b':')
}

/// The machine-readable code for a failure: a transport rejection, a full
/// scratch disk, the I/O error kind, or the first short code in the chain.
pub fn failure_code(error: &anyhow::Error) -> Option<String> {
    if let Some(transport) = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<TransportError>())
    {
        return Some(transport.code());
    }
    for cause in error.chain() {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return Some(if io.kind() == std::io::ErrorKind::StorageFull {
                "recovery_scratch_full".into()
            } else {
                format!("recovery_io_{:?}", io.kind()).to_ascii_lowercase()
            });
        }
    }
    error
        .chain()
        .map(|cause| cause.to_string())
        .find(|text| is_code(text))
}

/// Remove secrets from text bound for a log: every exact `secret`, bearer
/// credentials, URL user info and query strings, `token=`/`key=`-style
/// values, and any long token-like run of characters (capability tokens,
/// keys and signatures are long base64 or hex strings).
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut text = text.to_owned();
    for secret in secrets.iter().filter(|s| !s.is_empty()) {
        text = text.replace(secret, "[redacted]");
    }
    let text = redact_after(&text, &["bearer ", "Bearer ", "BEARER "]);
    let text = redact_assignments(&text);
    let text = redact_urls(&text);
    redact_long_runs(&text)
}

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '/' | '=' | '.' | '~' | '%')
}

/// Redact the token following any of `prefixes`.
fn redact_after(text: &str, prefixes: &[&str]) -> String {
    let mut out = text.to_owned();
    for prefix in prefixes {
        let mut result = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(at) = rest.find(prefix) {
            result.push_str(&rest[..at + prefix.len()]);
            rest = &rest[at + prefix.len()..];
            let end = rest.find(|c: char| !token_char(c)).unwrap_or(rest.len());
            if end > 0 {
                result.push_str("[redacted]");
            }
            rest = &rest[end..];
        }
        result.push_str(rest);
        out = result;
    }
    out
}

/// A name whose value is secret: it ends in one of these (`token`,
/// `api_token`, `accessToken`, `X-Amz-Signature`), so error codes that only
/// contain one (`recovery_key_invalid`) are not mistaken for assignments.
fn secret_name(word: &str) -> bool {
    let word = word.to_ascii_lowercase();
    [
        "token",
        "key",
        "secret",
        "password",
        "credential",
        "signature",
        "authorization",
    ]
    .iter()
    .any(|name| word.ends_with(name))
}

/// Redact the value of `token=...`, `"key": "..."`, `api_token: ...` and similar.
fn redact_assignments(text: &str) -> String {
    let word_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(word_char) {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(|c: char| !word_char(c)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        out.push_str(word);
        rest = after;
        if !secret_name(word) {
            continue;
        }
        // Optional closing quote and spaces, then `=` or `:`.
        let separator = after
            .char_indices()
            .find(|(_, c)| !matches!(c, '"' | '\'' | ' '))
            .filter(|(_, c)| matches!(c, '=' | ':'));
        let Some((at, _)) = separator else {
            continue;
        };
        let value_start = after[at + 1..]
            .find(|c: char| !matches!(c, '"' | '\'' | ' '))
            .map_or(after.len(), |v| at + 1 + v);
        let value_end = after[value_start..]
            .find(|c: char| !token_char(c))
            .map_or(after.len(), |e| value_start + e);
        if value_end > value_start {
            out.push_str(&after[..value_start]);
            out.push_str("[redacted]");
            rest = &after[value_end..];
        }
    }
    out.push_str(rest);
    out
}

/// Strip user info and query strings from URLs.
fn redact_urls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        out.push_str(&rest[..at + 3]);
        rest = &rest[at + 3..];
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')'))
            .unwrap_or(rest.len());
        let url = &rest[..end];
        let (authority, path) = url.split_at(url.find('/').unwrap_or(url.len()));
        match authority.rfind('@') {
            Some(at) => {
                out.push_str("[redacted]@");
                out.push_str(&authority[at + 1..]);
            }
            None => out.push_str(authority),
        }
        match path.find(['?', '#']) {
            Some(q) => {
                out.push_str(&path[..q]);
                out.push_str("?[redacted]");
            }
            None => out.push_str(path),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A canonical UUID is an identifier, not a secret.
fn is_uuid(run: &str) -> bool {
    run.len() == 36
        && run.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// A run of 32+ token characters that looks random: it has a digit, an
/// uppercase letter or base64 padding. Long snake_case error codes and
/// lowercase file names are not secrets; hex and base64 tokens practically
/// always contain a digit or uppercase letter. `.` and `/` end a run, so
/// paths and hosts survive.
fn token_like(run: &str) -> bool {
    run.len() >= 32
        && !is_uuid(run)
        && run.bytes().any(|b| {
            b.is_ascii_digit() || b.is_ascii_uppercase() || matches!(b, b'+' | b'=' | b'%')
        })
}
fn redact_long_runs(text: &str) -> String {
    let run_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '+' | '=' | '%');
    let mut out = String::with_capacity(text.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if token_like(run) {
            out.push_str("[redacted]");
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in text.chars() {
        if run_char(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}
