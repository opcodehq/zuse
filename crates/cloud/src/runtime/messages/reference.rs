//! A short name for one message, for logs and support.
use sha2::{Digest, Sha256};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The first 8 characters of the Crockford base32 of the SHA-256 of
/// `message_id`: what [`zuse_protocol::messages::Receipt::reference`] carries.
pub fn reference(message_id: &str) -> String {
    let digest = Sha256::digest(message_id.as_bytes());
    let bits = digest[..5]
        .iter()
        .fold(0u64, |bits, byte| bits << 8 | u64::from(*byte));
    (0..8)
        .rev()
        .map(|place| CROCKFORD[(bits >> (place * 5) & 31) as usize] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reference_is_the_start_of_the_ids_digest_in_crockford_base32() {
        assert_eq!(super::reference("message-1"), "KQNRG2T3");
        assert_eq!(super::reference("m1"), "S86Z5JAT");
    }
}
