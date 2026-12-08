//! Post-turn error & quota recovery from Antigravity's SQLite conversation DB.
//!
//! `agy` frequently settles upstream API failures (429 quota exhausted,
//! 502/503/404, `INVALID_THINKING_SIGNATURE`, Google `VALIDATION_REQUIRED`) as
//! `stopReason: "end_turn"` or `"refusal"`, leaving the real failure inside
//! `~/.gemini/antigravity-acp/conversations/<sessionId>.db` as an
//! `ERROR_MESSAGE` step (`step_type = 17`).
//!
//! Snapshotting `MAX(idx)` before `session/prompt` and inspecting newly written
//! steps read-only after settlement surfaces the real error, quota reset time
//! (`AgentEvent::UsageLimit`), or account-verification URL instead of silently
//! completing an empty turn.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags};

use super::antigravity_paths;

/// Antigravity `steps.step_type` enum codes (verified live against `agy 1.5.26`).
const STEP_TYPE_PLANNER_RESPONSE: i64 = 15;
const STEP_TYPE_ERROR_MESSAGE: i64 = 17;
/// `steps.status` for a completed step (`DONE`).
const STEP_STATUS_DONE: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AntigravityTurnFailure {
    pub message: String,
    pub is_quota: bool,
    pub resets_at: Option<i64>,
}

pub(crate) fn conversation_db_path(session_id: &str) -> Option<PathBuf> {
    if session_id.is_empty()
        || session_id.contains('/')
        || session_id.contains('\\')
        || session_id.contains("..")
    {
        return None;
    }
    antigravity_paths::home().ok().map(|home| {
        home.join("antigravity-acp")
            .join("conversations")
            .join(format!("{session_id}.db"))
    })
}

fn open_readonly(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    Some(conn)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepCursor {
    /// Conversation DB does not exist yet or `steps` has no rows; include step `0`.
    Empty,
    /// Inspect only steps strictly after `idx`.
    After(i64),
    /// Pre-turn snapshot failed (e.g. locked or corrupt DB); skip post-turn
    /// inspection so historical errors from prior turns cannot be re-reported.
    Unavailable,
}

/// Snapshot the highest `steps.idx` before sending `session/prompt`.
pub(crate) fn snapshot_max_step_idx(path: &Path) -> StepCursor {
    if !path.exists() {
        return StepCursor::Empty;
    }
    let Some(conn) = open_readonly(path) else {
        return StepCursor::Unavailable;
    };
    match conn.query_row("SELECT MAX(idx) FROM steps", [], |row| {
        row.get::<_, Option<i64>>(0)
    }) {
        Ok(Some(idx)) => StepCursor::After(idx),
        Ok(None) => StepCursor::Empty,
        Err(_) => StepCursor::Unavailable,
    }
}

/// Inspect new steps (`idx > after_idx`) written during the just-settled turn.
/// Only reports a failure when an `ERROR_MESSAGE` (`step_type = 17`) occurred
/// AFTER any successful `PLANNER_RESPONSE` (`step_type = 15, status = 3`) in
/// the same turn, so recovered transient retries are never misreported.
pub(crate) fn inspect_turn_outcome(
    path: &Path,
    cursor: StepCursor,
) -> Option<AntigravityTurnFailure> {
    let threshold = match cursor {
        StepCursor::Empty => -1,
        StepCursor::After(idx) => idx,
        StepCursor::Unavailable => return None,
    };
    let conn = open_readonly(path)?;
    let mut stmt = conn
        .prepare(
            "SELECT idx, step_type, status, error_details, step_payload \
             FROM steps WHERE idx > ?1 ORDER BY idx ASC",
        )
        .ok()?;
    let rows = stmt
        .query_map([threshold], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
                row.get::<_, Option<Vec<u8>>>(4)?,
            ))
        })
        .ok()?;

    let mut last_planner_done_idx: Option<i64> = None;
    let mut last_error_step: Option<(i64, Vec<u8>, Vec<u8>)> = None;

    for row in rows.flatten() {
        let (idx, step_type, status, error_details, step_payload) = row;
        if step_type == STEP_TYPE_PLANNER_RESPONSE && status == STEP_STATUS_DONE {
            last_planner_done_idx = Some(idx);
        } else if step_type == STEP_TYPE_ERROR_MESSAGE {
            last_error_step = Some((
                idx,
                error_details.unwrap_or_default(),
                step_payload.unwrap_or_default(),
            ));
        }
    }

    let (err_idx, error_details, step_payload) = last_error_step?;
    if last_planner_done_idx.is_some_and(|ok_idx| ok_idx > err_idx) {
        return None;
    }

    let mut strings = Vec::new();
    extract_proto_strings(&error_details, 0, &mut strings);
    extract_proto_strings(&step_payload, 0, &mut strings);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    classify_error_strings(&strings, now_ms)
}

/// Recursively extract printable UTF-8 length-delimited strings from raw
/// protobuf wire bytes. Tolerant of arbitrary nested messages and unknown tags.
fn extract_proto_strings(bytes: &[u8], depth: u8, out: &mut Vec<String>) {
    if depth > 6 || bytes.is_empty() || out.len() >= 64 {
        return;
    }
    let mut i = 0;
    while i < bytes.len() && out.len() < 64 {
        let Some((tag, next)) = read_varint(bytes, i) else {
            break;
        };
        i = next;
        let wire_type = tag & 0x07;
        match wire_type {
            0 => {
                // Varint
                let Some((_, n)) = read_varint(bytes, i) else {
                    break;
                };
                i = n;
            }
            1 => {
                // 64-bit
                if i + 8 > bytes.len() {
                    break;
                }
                i += 8;
            }
            2 => {
                // Length-delimited: either nested message or UTF-8 string
                let Some((len, n)) = read_varint(bytes, i) else {
                    break;
                };
                i = n;
                let Ok(len) = usize::try_from(len) else {
                    break;
                };
                if i.saturating_add(len) > bytes.len() {
                    break;
                }
                let slice = &bytes[i..i + len];
                i += len;
                if let Ok(s) = std::str::from_utf8(slice) {
                    let trimmed = s.trim();
                    if is_plausible_text(trimmed) {
                        out.push(trimmed.to_owned());
                    } else if slice.len() >= 2 {
                        extract_proto_strings(slice, depth + 1, out);
                    }
                } else if slice.len() >= 2 {
                    extract_proto_strings(slice, depth + 1, out);
                }
            }
            5 => {
                // 32-bit
                if i + 4 > bytes.len() {
                    break;
                }
                i += 4;
            }
            _ => break,
        }
    }
}

fn read_varint(bytes: &[u8], mut i: usize) -> Option<(u64, usize)> {
    let mut value: u64 = 0;
    let mut shift = 0u32;
    while i < bytes.len() && shift < 64 {
        let b = bytes[i];
        i += 1;
        value |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some((value, i));
        }
        shift += 7;
    }
    None
}

fn is_plausible_text(s: &str) -> bool {
    if s.len() < 4 || s.len() > 8192 {
        return false;
    }
    let printable = s
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .count();
    let total = s.chars().count();
    total > 0 && printable * 100 / total >= 95 && s.chars().any(|c| c.is_ascii_alphabetic())
}

fn classify_error_strings(strings: &[String], now_ms: i64) -> Option<AntigravityTurnFailure> {
    if strings.is_empty() {
        return None;
    }
    let joined = strings.join("\n");
    let lower = joined.to_ascii_lowercase();

    // 1. Account verification required (Google VALIDATION_REQUIRED).
    if lower.contains("validation_required") || lower.contains("validation_url") {
        let url = extract_https_url(&joined);
        let message = match url {
            Some(u) => format!("Antigravity requires account verification before continuing: {u}"),
            None => "Antigravity requires account verification before continuing.".into(),
        };
        return Some(AntigravityTurnFailure {
            message,
            is_quota: false,
            resets_at: None,
        });
    }

    // 2. Broken thinking signature (session cannot continue).
    if lower.contains("invalid_thinking_signature") || lower.contains("invalid thinking signature")
    {
        return Some(AntigravityTurnFailure {
            message: "Antigravity rejected this session's thinking signature (INVALID_THINKING_SIGNATURE). Start a new chat to continue.".into(),
            is_quota: false,
            resets_at: None,
        });
    }

    // 3. Quota / rate-limit exhaustion (429 / RESOURCE_EXHAUSTED).
    let is_quota = lower.contains("resource_exhausted")
        || lower.contains("quota")
        || lower.contains("rate limit")
        || lower.contains("rate_limit")
        || mentions_http_429(&lower);
    if is_quota {
        let resets_at = parse_reset_time_ms(&joined, now_ms);
        let summary = best_human_message(strings)
            .unwrap_or_else(|| "Antigravity model quota exhausted (429).".into());
        return Some(AntigravityTurnFailure {
            message: summary,
            is_quota: true,
            resets_at,
        });
    }

    // 4. General upstream error recorded in ERROR_MESSAGE.
    let summary = best_human_message(strings)?;
    Some(AntigravityTurnFailure {
        message: summary,
        is_quota: false,
        resets_at: None,
    })
}

fn mentions_http_429(lower: &str) -> bool {
    if lower.contains("too many requests") {
        return true;
    }
    const PATTERNS: &[&str] = &[
        "http 429",
        "http/1.1 429",
        "http/2 429",
        "status 429",
        "status: 429",
        "code 429",
        "code: 429",
        "error 429",
        "(429)",
        "(429 ",
        "429 too many",
        "429 resource",
        "\"code\":429",
        "\"code\": 429",
        "\"status\":429",
        "\"status\": 429",
    ];
    PATTERNS.iter().any(|pat| {
        let mut search = lower;
        while let Some(idx) = search.find(pat) {
            let after = &search[idx + pat.len()..];
            if !pat.ends_with("429") || after.as_bytes().first().is_none_or(|b| !b.is_ascii_digit())
            {
                return true;
            }
            search = after;
        }
        false
    })
}

fn best_human_message(strings: &[String]) -> Option<String> {
    // Prefer a JSON error `message` field if one of the extracted blobs is JSON.
    for s in strings {
        if let Some(start) = s.find('{')
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&s[start..])
            && let Some(msg) = v
                .get("error")
                .and_then(|e| e.get("message"))
                .or_else(|| v.get("message"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
        {
            return Some(msg.to_owned());
        }
    }
    // Otherwise pick the cleanest human-readable sentence (skipping stack traces
    // and raw protobuf/internal enum tokens).
    strings
        .iter()
        .map(|s| s.trim())
        .filter(|s| {
            s.len() >= 8
                && s.contains(' ')
                && !s.starts_with("CORTEX_")
                && !s.starts_with("type.googleapis.com")
                && !s.starts_with("goroutine ")
        })
        .min_by_key(|s| {
            // Prefer concise user-facing error summaries over multi-KB stack dumps.
            let is_stack = s.contains("\n\t") || s.contains("stack trace");
            (is_stack, s.len() > 400, s.len())
        })
        .map(|s| {
            let first = s.lines().next().unwrap_or(s).trim();
            if first.len() > 300 {
                let mut end = 300;
                while !first.is_char_boundary(end) {
                    end -= 1;
                }
                format!("{}…", &first[..end])
            } else {
                first.to_owned()
            }
        })
}

fn extract_https_url(text: &str) -> Option<String> {
    let start = text.find("https://")?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | '}' | ',' | '\\'))
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches('.');
    (url.len() > "https://".len()).then(|| url.to_owned())
}

/// Parse an absolute RFC3339 timestamp (`2026-12-08T18:00:00Z`) or a relative
/// reset phrase (`Resets in 2h 15m`, `in 45m`, `in 30s`) into epoch milliseconds.
fn parse_reset_time_ms(text: &str, now_ms: i64) -> Option<i64> {
    // 1. Absolute ISO-8601 timestamp (e.g. "2026-12-08T18:00:00Z" or with offset).
    for token in text.split(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ')' | ']' | '}' | '(' | '[')
    }) {
        if token.len() >= 20
            && token.as_bytes().get(4) == Some(&b'-')
            && token.as_bytes().get(10) == Some(&b'T')
            && let Ok(dt) = chrono::DateTime::parse_from_rfc3339(token)
        {
            return Some(dt.timestamp_millis());
        }
    }

    // 2. Relative duration ("Resets in 2h 15m", "reset in 45m 10s", "retry in 30s").
    let lower = text.to_ascii_lowercase();
    let anchor = lower
        .find("resets in ")
        .map(|i| i + "resets in ".len())
        .or_else(|| lower.find("reset in ").map(|i| i + "reset in ".len()))
        .or_else(|| lower.find("retry in ").map(|i| i + "retry in ".len()))?;
    let tail = &lower[anchor..];
    let mut total_secs: i64 = 0;
    let mut matched = false;
    let mut num = String::new();
    for ch in tail.chars().take(48) {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else if !num.is_empty() {
            let n = num.parse::<i64>().ok()?;
            num.clear();
            let unit_secs = match ch {
                'd' => 86_400,
                'h' => 3_600,
                'm' => 60,
                's' => 1,
                ' ' => continue,
                _ => break,
            };
            let delta = n.checked_mul(unit_secs)?;
            total_secs = total_secs.checked_add(delta)?;
            matched = true;
        } else if matches!(ch, '.' | ',' | '\n' | ')' | '"') {
            break;
        }
    }
    if !matched || total_secs <= 0 {
        return None;
    }
    total_secs
        .checked_mul(1_000)
        .and_then(|ms| now_ms.checked_add(ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_proto_string(field_num: u32, text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let tag = ((field_num as u64) << 3) | 2;
        push_varint(&mut out, tag);
        push_varint(&mut out, text.len() as u64);
        out.extend_from_slice(text.as_bytes());
        out
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn create_test_db(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute(
            "CREATE TABLE steps (
                idx INTEGER PRIMARY KEY,
                step_type INTEGER NOT NULL DEFAULT 0,
                status INTEGER NOT NULL DEFAULT 0,
                error_details BLOB,
                step_payload BLOB
            )",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn quota_error_extracts_message_and_reset_time() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sess.db");
        assert_eq!(snapshot_max_step_idx(&db), StepCursor::Empty);

        let conn = create_test_db(&db);
        assert_eq!(snapshot_max_step_idx(&db), StepCursor::Empty);

        conn.execute(
            "INSERT INTO steps (idx, step_type, status, error_details, step_payload) VALUES (1, 15, 3, NULL, NULL)",
            [],
        )
        .unwrap();
        assert_eq!(snapshot_max_step_idx(&db), StepCursor::After(1));

        let err_blob = encode_proto_string(
            1,
            "Model quota exhausted (429 RESOURCE_EXHAUSTED). Resets in 2h 30m.",
        );
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, error_details, step_payload) VALUES (2, 17, 7, ?1, NULL)",
            [&err_blob],
        )
        .unwrap();

        let failure =
            inspect_turn_outcome(&db, StepCursor::After(1)).expect("expected quota failure");
        assert!(failure.is_quota);
        assert!(failure.message.contains("quota exhausted"));
        assert!(failure.resets_at.is_some());
    }

    #[test]
    fn unavailable_snapshot_skips_post_turn_inspection() {
        let dir = tempfile::tempdir().unwrap();
        let corrupt = dir.path().join("corrupt.db");
        std::fs::write(&corrupt, b"not a sqlite database").unwrap();
        assert_eq!(snapshot_max_step_idx(&corrupt), StepCursor::Unavailable);

        let valid = dir.path().join("valid.db");
        let conn = create_test_db(&valid);
        let err_blob = encode_proto_string(1, "Historical error from prior turn");
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, error_details, step_payload) VALUES (0, 17, 7, ?1, NULL)",
            [&err_blob],
        )
        .unwrap();
        assert_eq!(inspect_turn_outcome(&valid, StepCursor::Unavailable), None);
        assert!(inspect_turn_outcome(&valid, StepCursor::Empty).is_some());
    }

    #[test]
    fn recovered_error_followed_by_done_planner_response_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("sess2.db");
        let conn = create_test_db(&db);
        let err_blob = encode_proto_string(1, "Upstream 503 Service Unavailable");
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, error_details, step_payload) VALUES (2, 17, 7, ?1, NULL)",
            [&err_blob],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO steps (idx, step_type, status, error_details, step_payload) VALUES (3, 15, 3, NULL, NULL)",
            [],
        )
        .unwrap();
        assert_eq!(inspect_turn_outcome(&db, StepCursor::After(1)), None);
    }

    #[test]
    fn validation_required_and_thinking_signature_errors_are_classified() {
        let val = classify_error_strings(
            &[
                r#"{"error":{"status":"VALIDATION_REQUIRED","validation_url":"https://accounts.google.com/verify?token=abc"}}"#.into(),
            ],
            1_000_000,
        )
        .unwrap();
        assert!(!val.is_quota);
        assert!(
            val.message
                .contains("https://accounts.google.com/verify?token=abc")
        );

        let sig = classify_error_strings(
            &["API failed with INVALID_THINKING_SIGNATURE".into()],
            1_000_000,
        )
        .unwrap();
        assert!(!sig.is_quota);
        assert!(sig.message.contains("INVALID_THINKING_SIGNATURE"));
    }

    #[test]
    fn non_quota_error_containing_digits_429_is_not_misclassified() {
        let err = classify_error_strings(
            &["Upstream 503 Service Unavailable (request 429701)".into()],
            1_000_000,
        )
        .unwrap();
        assert!(!err.is_quota);
        assert!(err.message.contains("503"));

        let quota =
            classify_error_strings(&["HTTP 429 Too Many Requests".into()], 1_000_000).unwrap();
        assert!(quota.is_quota);
    }

    #[test]
    fn parses_rfc3339_and_relative_reset_times_without_overflow() {
        let abs = parse_reset_time_ms("Quota resets at 2026-12-08T18:00:00Z", 0).unwrap();
        assert_eq!(
            abs,
            chrono::DateTime::parse_from_rfc3339("2026-12-08T18:00:00Z")
                .unwrap()
                .timestamp_millis()
        );
        let rel = parse_reset_time_ms("Rate limit hit. Resets in 1h 15m.", 10_000).unwrap();
        assert_eq!(rel, 10_000 + (3600 + 15 * 60) * 1000);

        let overflow = classify_error_strings(
            &["Model quota exhausted. Resets in 9223372036854775807s.".into()],
            10_000,
        )
        .unwrap();
        assert!(overflow.is_quota);
        assert_eq!(overflow.resets_at, None);
    }
}
