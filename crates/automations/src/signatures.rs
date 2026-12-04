//! Verify provider signatures on the exact received bytes, before JSON parsing.
use hmac::{Hmac, Mac};
use sha2::Sha256;
fn verify(secret: &str, supplied: &str, prefix: &str, parts: &[&[u8]]) -> bool {
    if secret.is_empty() {
        return false;
    }
    let Some(hex) = supplied.strip_prefix(prefix).filter(|v| v.len() == 64) else {
        return false;
    };
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let bytes: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks_exact(2)
        .map(|v| Some(digit(v[0])? * 16 + digit(v[1])?))
        .collect();
    let Some(bytes) = bytes else { return false };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    for part in parts {
        mac.update(part)
    }
    mac.verify_slice(&bytes).is_ok()
}
pub fn slack(secret: &str, timestamp: &str, signature: &str, body: &[u8], now_ms: i64) -> bool {
    let Some(time) = timestamp
        .parse::<i64>()
        .ok()
        .filter(|v| *v >= 0 && *v <= i64::MAX / 1000)
    else {
        return false;
    };
    if now_ms.abs_diff(time * 1000) > 300_000 {
        return false;
    }
    verify(
        secret,
        signature,
        "v0=",
        &[b"v0:", timestamp.as_bytes(), b":", body],
    )
}
pub fn github(secret: &str, signature: &str, body: &[u8]) -> bool {
    verify(secret, signature, "sha256=", &[body])
}
