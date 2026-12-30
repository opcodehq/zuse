//! Checks the tickets Zuse's API signs, with its public key alone.
use anyhow::Context;
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
use zuse_protocol::phone_relay::{Claims, TICKET_AUDIENCE, TICKET_MS, TICKET_TYPE};
use zuse_serve::relay::Admit;

/// `key` is the public half of the API's signing key, as a JWK.
pub fn admit(key: &str, issuer: &str) -> anyhow::Result<Admit> {
    let jwk: serde_json::Value = serde_json::from_str(key).context("Not a JSON key")?;
    anyhow::ensure!(
        jwk.get("d").is_none(),
        "This is the private key. Give the relay only the public one"
    );
    let key = DecodingKey::from_jwk(&serde_json::from_value(jwk).context("Not a public key")?)?;
    let mut checks = Validation::new(Algorithm::EdDSA);
    checks.set_issuer(&[issuer.trim_end_matches('/')]);
    checks.set_audience(&[TICKET_AUDIENCE]);
    checks.leeway = 30;
    Ok(std::sync::Arc::new(move |ticket| {
        if ticket.len() > 4096 {
            return None;
        }
        let ticket = decode::<Claims>(ticket, &key, &checks).ok()?;
        let Claims { sub, iat, exp, .. } = ticket.claims;
        let short = exp > iat && exp - iat <= TICKET_MS / 1000;
        // The API signs other things for other places with the same key.
        (ticket.header.typ.as_deref() == Some(TICKET_TYPE) && short && !sub.is_empty())
            .then_some(sub)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header, encode};

    // Made up for this test.
    const PUBLIC: &str =
        r#"{"kty":"OKP","crv":"Ed25519","x":"11qYAYKxCrfVS_7TyWQHOg7hcvPapiMlrwIaaPcHURo"}"#;
    const PRIVATE: &str = "302e020100300506032b657004220420\
        9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
    const ISSUER: &str = "https://api.example.test";

    fn now() -> i64 {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        now.unwrap().as_secs() as i64
    }
    fn ticket(kind: &str, change: impl FnOnce(&mut Claims)) -> String {
        let mut claims = Claims {
            iss: ISSUER.into(),
            aud: TICKET_AUDIENCE.into(),
            sub: "account".into(),
            iat: now(),
            exp: now() + TICKET_MS / 1000,
        };
        change(&mut claims);
        let mut header = Header::new(Algorithm::EdDSA);
        header.typ = Some(kind.into());
        let der: Vec<u8> = (0..PRIVATE.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&PRIVATE[at..at + 2], 16).unwrap())
            .collect();
        let key = EncodingKey::from_ed_der(&der);
        encode(&header, &claims, &key).unwrap()
    }

    #[test]
    fn only_a_fresh_relay_ticket_of_this_service_opens_the_relay() {
        let admit = admit(PUBLIC, ISSUER).unwrap();
        assert_eq!(
            admit(&ticket(TICKET_TYPE, |_| {})).as_deref(),
            Some("account")
        );
        for wrong in [
            ticket("at+jwt", |_| {}),
            ticket(TICKET_TYPE, |claims| {
                claims.iss = "https://other.test".into()
            }),
            ticket(TICKET_TYPE, |claims| claims.aud = "zuse-model-proxy".into()),
            ticket(TICKET_TYPE, |claims| {
                claims.iat -= 600;
                claims.exp -= 600;
            }),
            ticket(TICKET_TYPE, |claims| claims.exp += 86_400),
            ticket(TICKET_TYPE, |claims| claims.sub.clear()),
            "f".repeat(64),
        ] {
            assert_eq!(admit(&wrong), None);
        }
    }
}
