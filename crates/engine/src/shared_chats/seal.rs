//! What a link's secret opens. The secret sits after the `#` of the link, so
//! a browser never sends it; the servers get only a token made from it.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
};
use std::io::Write;
use uuid::Uuid;
use zeroize::Zeroizing;
use zuse_protocol::shared_chats::Header;

const TOKEN: &[u8] = b"zuse shared chat: view token v1";
const CONTENT: &[u8] = b"zuse shared chat: content key v1";

struct Bytes32;
impl KeyType for Bytes32 {
    fn len(&self) -> usize {
        32
    }
}

pub(super) fn random() -> anyhow::Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    SystemRandom::new()
        .fill(bytes.as_mut_slice())
        .map_err(|_| anyhow::anyhow!("Secure random numbers are unavailable"))?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice())))
}

fn derive(secret: &str, purpose: &[u8]) -> anyhow::Result<Zeroizing<[u8; 32]>> {
    let invalid = || anyhow::anyhow!("Invalid shared chat secret");
    let raw = Zeroizing::new(URL_SAFE_NO_PAD.decode(secret).map_err(|_| invalid())?);
    anyhow::ensure!(raw.len() == 32, "Invalid shared chat secret");
    let mut out = Zeroizing::new([0u8; 32]);
    Salt::new(HKDF_SHA256, &[])
        .extract(&raw)
        .expand(&[purpose], Bytes32)
        .and_then(|okm| okm.fill(out.as_mut_slice()))
        .map_err(|_| invalid())?;
    Ok(out)
}

/// What a viewer shows the relay.
pub(super) fn view_token(secret: &str) -> anyhow::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(derive(secret, TOKEN)?.as_slice()))
}

pub(super) struct Sealer {
    share: Uuid,
    key: LessSafeKey,
    random: SystemRandom,
}
impl Sealer {
    pub(super) fn new(share: Uuid, secret: &str) -> anyhow::Result<Self> {
        let key = UnboundKey::new(&AES_256_GCM, derive(secret, CONTENT)?.as_slice())
            .map_err(|_| anyhow::anyhow!("Invalid shared chat secret"))?;
        Ok(Self {
            share,
            key: LessSafeKey::new(key),
            random: SystemRandom::new(),
        })
    }
    /// Compressed, then sealed to this share and this place in its stream.
    pub(super) fn seal(&self, header: Header, body: &[u8]) -> anyhow::Result<Vec<u8>> {
        let failed = || anyhow::anyhow!("Could not seal the shared chat");
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(body)?;
        let mut sealed = gzip.finish()?;
        let mut nonce = [0u8; NONCE_LEN];
        self.random.fill(&mut nonce).map_err(|_| failed())?;
        let header = header.encode();
        let mut aad = self.share.as_bytes().to_vec();
        aad.extend_from_slice(&header);
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut sealed,
            )
            .map_err(|_| failed())?;
        let mut frame = Vec::with_capacity(header.len() + nonce.len() + sealed.len());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(&nonce);
        frame.append(&mut sealed);
        Ok(frame)
    }
    #[cfg(test)]
    pub(super) fn open(&self, frame: &[u8]) -> Option<(Header, serde_json::Value)> {
        use std::io::Read;
        use zuse_protocol::shared_chats::HEADER;
        let header = Header::decode(frame)?;
        let nonce: [u8; NONCE_LEN] = frame[HEADER..HEADER + NONCE_LEN].try_into().ok()?;
        let mut aad = self.share.as_bytes().to_vec();
        aad.extend_from_slice(&frame[..HEADER]);
        let mut sealed = frame[HEADER + NONCE_LEN..].to_vec();
        let body = self
            .key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(aad),
                &mut sealed,
            )
            .ok()?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(&*body)
            .read_to_string(&mut text)
            .ok()?;
        Some((header, serde_json::from_str(&text).ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_protocol::shared_chats::Kind;

    const SECRET: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8";

    #[test]
    fn a_frame_opens_only_with_its_link_and_in_its_place() {
        let share = Uuid::from_u128(1);
        let header = Header {
            kind: Kind::Snapshot,
            stream: [7; 8],
            seq: 3,
        };
        let sealer = Sealer::new(share, SECRET).unwrap();
        let frame = sealer.seal(header, br#"{"reset":[]}"#).unwrap();
        assert_eq!(
            sealer.open(&frame),
            Some((header, serde_json::json!({"reset":[]})))
        );
        let other = random().unwrap();
        assert!(Sealer::new(share, &other).unwrap().open(&frame).is_none());
        let elsewhere = Sealer::new(Uuid::from_u128(2), SECRET).unwrap();
        assert!(elsewhere.open(&frame).is_none());
        let mut moved = frame.clone();
        moved[16] += 1;
        assert!(sealer.open(&moved).is_none());
    }

    /// The web page derives the same token; its test holds the same value.
    #[test]
    fn the_view_token_is_what_the_web_page_derives() {
        assert_eq!(view_token(SECRET).unwrap(), VIEW_TOKEN);
        assert!(view_token("short").is_err());
    }
    const VIEW_TOKEN: &str = "SpP91Q_7fRhxxPUosE2A8DhdBrseAzT1Dy2vKqwgQmM";
}
