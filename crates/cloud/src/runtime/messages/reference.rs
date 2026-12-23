//! A short name for one message, for logs and support.

/// What [`zuse_protocol::messages::Receipt::reference`] carries: the first 8
/// characters of the Crockford base32 of the SHA-256 of `message_id`. One
/// implementation for the app, the server and the computer
/// (`zuse_message_trace::reference`).
pub use zuse_message_trace::ref_of as reference;

#[cfg(test)]
mod tests {
    #[test]
    fn a_reference_is_the_start_of_the_ids_digest_in_crockford_base32() {
        assert_eq!(super::reference("message-1"), "KQNRG2T3");
        assert_eq!(super::reference("m1"), "S86Z5JAT");
    }
}
