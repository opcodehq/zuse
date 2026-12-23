//! What must never leave a device or reach a terminal: secrets and people's
//! content. Applied to every line of a diagnostics bundle. It removes when
//! in doubt: an id that looks like a secret is lost, never the other way
//! round.
//!
//! The same rules as `scripts/trace.py`, checked against the same cases
//! (`fixtures/redaction.json`).

use regex::{Captures, Regex};
use std::sync::LazyLock;

const SECRET_KEY: &str = r"[A-Za-z0-9_.-]*(?:token|secret|passw(?:or)?d|authorization|cookie|signature|credential|api[_-]?key|private[_-]?key|session[_-]?key|bearer|ticket|otp|verifier|assertion)[A-Za-z0-9_.-]*";
const CONTENT_KEY: &str = r"(?:text|prompt|content|body|input|message_text|draft|title|summary_text|file_name|filename|path_text|stdout|stderr|output)";
const VALUE: &str = r#""(?:[^"\\]|\\.)*"|'[^']*'|[^\s,;&}\]]+"#;

static RULES: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    let rule =
        |pattern: &str, with: &'static str| (Regex::new(pattern).expect("redaction rule"), with);
    vec![
        // Whole connection strings and URL credentials.
        rule(
            r"(?i)\b((?:postgres(?:ql)?|mysql|redis|amqps?|mongodb(?:\+srv)?)://)\S+",
            "${1}<redacted>",
        ),
        rule(r"(?i)\b(https?://)[^/\s:@]+:[^/\s@]+@", "${1}<redacted>@"),
        // A URL keeps its origin and path; the query (signatures, tokens) goes.
        rule(
            r#"(?i)\b(https?://[^\s?#"'<>]+)[?#][^\s"'<>]*"#,
            "${1}?[redacted]",
        ),
        rule(
            r"(?i)\b(Bearer|Basic|DPoP)\s+[A-Za-z0-9._~+/=-]{8,}",
            "${1} <redacted>",
        ),
        rule(
            r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}(?:\.[A-Za-z0-9_-]*)?",
            "<redacted-jwt>",
        ),
        rule(
            r"\b(?:sk|pk|rk)-[A-Za-z0-9_-]{16,}|\bgh[pousr]_[A-Za-z0-9]{20,}|\bgithub_pat_[A-Za-z0-9_]{20,}|\bxox[a-z]-[A-Za-z0-9-]{10,}|\bAKIA[0-9A-Z]{16}\b|\bwhsec_[A-Za-z0-9]{16,}|\b[a-z]{2,8}_(?:live|test|secret)_[A-Za-z0-9]{16,}",
            "<redacted-key>",
        ),
        rule(
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)",
            "<redacted-private-key>",
        ),
        rule(
            &format!(r#"(?i)(["']?\b{SECRET_KEY}["']?\s*[=:]\s*)(?:{VALUE})"#),
            "${1}<redacted>",
        ),
        rule(
            &format!(r#"(?i)(["']?\b{CONTENT_KEY}["']?\s*[=:]\s*)(?:{VALUE})"#),
            "${1}<redacted-content>",
        ),
        rule(
            r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}\b",
            "<email>",
        ),
    ]
});
static LONG_OPAQUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?:(?P<key>[A-Za-z0-9_.-]+)\s*[=:]\s*"?)?(?P<value>\b[A-Za-z0-9+/_-]{40,}={0,2})"#,
    )
    .expect("opaque rule")
});
/// Names whose long values are digests or ids, not secrets.
static PLAIN_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:sha256|sha|digest|fingerprint|hash|checksum|revision|commit|etag|id|ref|command|message|queue|launch|turn|session|conversation|workspace|operation|machine|thread|subject|generation|sandbox|incarnation)$").expect("key rule")
});
static ID_SHAPED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z][a-z0-9]{1,24}[_-][0-9A-Za-z_-]+$").expect("id rule"));

fn opaque(found: &Captures<'_>) -> String {
    let whole = found.get(0).map_or("", |m| m.as_str());
    let key = found.name("key").map_or("", |m| m.as_str());
    let value = found.name("value").map_or("", |m| m.as_str());
    let word = value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if PLAIN_KEY.is_match(key) && word || value.len() <= 128 && ID_SHAPED.is_match(value) {
        return whole.to_owned();
    }
    format!("{}<redacted-opaque>", &whole[..whole.len() - value.len()])
}

/// `text` with secrets and content removed.
pub fn redact(text: &str) -> String {
    let mut text = text.to_owned();
    for (pattern, with) in RULES.iter() {
        if pattern.is_match(&text) {
            text = pattern.replace_all(&text, *with).into_owned();
        }
    }
    LONG_OPAQUE.replace_all(&text, opaque).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> serde_json::Value {
        serde_json::from_str(include_str!("../fixtures/redaction.json")).unwrap()
    }

    #[test]
    fn secrets_and_content_are_removed() {
        let cases = cases();
        let removed = cases["removed"].as_array().unwrap();
        assert!(removed.len() >= 15);
        for case in removed {
            let cleaned = redact(case["line"].as_str().unwrap());
            for piece in case["forbidden"].as_array().unwrap() {
                assert!(
                    !cleaned.contains(piece.as_str().unwrap()),
                    "{}: {cleaned}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn ids_codes_and_digests_survive() {
        for line in cases()["kept"].as_array().unwrap() {
            let line = line.as_str().unwrap();
            assert_eq!(redact(line), line);
        }
    }

    #[test]
    fn redacting_twice_changes_nothing_more() {
        for case in cases()["removed"].as_array().unwrap() {
            let once = redact(case["line"].as_str().unwrap());
            assert_eq!(redact(&once), once, "{}", case["name"]);
        }
    }
}
