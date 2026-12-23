//! The reference a person sees beside a failed or waiting message:
//! `Reference: 7KQ2M9XA`. It is derived from the message id, so the app, the
//! server and the computer all compute the same one with no lookup, and a
//! screenshot is enough to find the message.

use sha2::{Digest, Sha256};

/// Crockford base32: no I, L, O or U, so it survives being read aloud.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
pub const LENGTH: usize = 8;

/// First 40 bits of SHA-256 of the message id, as 8 characters.
pub fn ref_of(message_id: &str) -> String {
    let digest = Sha256::digest(message_id.as_bytes());
    let number = digest[..5]
        .iter()
        .fold(0u64, |number, byte| number << 8 | u64::from(*byte));
    (0..LENGTH)
        .map(|index| ALPHABET[(number >> (35 - 5 * index) & 31) as usize] as char)
        .collect()
}

/// A reference as a person typed it: any case, spaces around it, and the
/// letters people confuse (O for 0, I and L for 1). `None` when it is not one.
pub fn parse(typed: &str) -> Option<String> {
    let cleaned: String = typed
        .trim()
        .chars()
        .map(|character| match character.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    (cleaned.len() == LENGTH && cleaned.bytes().all(|byte| ALPHABET.contains(&byte)))
        .then_some(cleaned)
}

/// The tail of a user-visible failure: ` (code) Reference: 7KQ2M9XA`.
pub fn suffix(code: &str, message_id: &str) -> String {
    format!(" ({code}) Reference: {}", ref_of(message_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same vectors scripts/test_trace.py checks: the trace command and
    /// every app must agree on a message's reference.
    #[test]
    fn shared_vectors() {
        let vectors: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../fixtures/references.json")).unwrap();
        assert!(vectors.len() >= 5);
        for vector in vectors {
            let id = vector["messageId"].as_str().unwrap();
            assert_eq!(ref_of(id), vector["ref"].as_str().unwrap(), "{id}");
        }
    }

    #[test]
    fn typed_references_read_back() {
        let reference = ref_of("m-1");
        assert_eq!(
            parse(&format!("  {} ", reference.to_lowercase())),
            Some(reference)
        );
        assert_eq!(parse("oIl00000"), Some("01100000".to_owned()));
        assert_eq!(parse("short"), None);
        assert_eq!(parse("UUUUUUUU"), None);
        assert_eq!(parse("7KQ2M9XA7"), None);
    }

    #[test]
    fn suffix_keeps_the_code_and_the_reference() {
        assert_eq!(
            suffix("file-missing", "m-1"),
            format!(" (file-missing) Reference: {}", ref_of("m-1"))
        );
    }
}
