//! Opaque workspace gateway framing, compatible with retained v2/v3 runtimes.
pub const LEGACY_PROTOCOL: &str = "zuse-workspace-v1";
pub const PROTOCOL: &str = "zuse-workspace-v2";
pub const PENDING_PROTOCOL: &str = "zuse-workspace-v3";
/// Inner RPC is negotiated separately from the retained gateway's outer framing.
pub const RUST_PROTOCOL: &str = "zuse-workspace-rust-v1";
pub fn supports_availability(protocol: &str) -> bool {
    protocol == PENDING_PROTOCOL || protocol == RUST_PROTOCOL
}
pub const RUST_RPC: &str = "zuse-rpc-v1";
pub const LEGACY_RPC: &str = "zuse-effect-rpc-v1";
pub const COMPRESSION_QUERY: &str = "compression";
pub const COMPRESSION_HEADER: &str = "x-zuse-gateway-compression";
pub const DEFLATE_STREAM_V1: &str = "deflate-stream-v1";
pub const MAX_PAYLOAD: usize = 8 * 1024 * 1024;
pub const MAX_FRAME: usize = MAX_PAYLOAD + 521;
/// Keepalive on every gateway socket, both directions. The gateway pings
/// each peer this often and each peer pings the gateway after this long
/// without hearing from it, so an idle socket (a chat with no running
/// message) always carries a frame well inside every proxy's idle limit.
/// One value for both ends: they used to be separate literals.
pub const PING_EVERY: std::time::Duration = std::time::Duration::from_secs(15);
/// A socket silent for this long is dead (half-open after a sleep, a network
/// change or a killed peer): either end drops it and the owner reconnects.
/// Three missed pings, so one slow pong never drops a healthy socket.
pub const SILENCE_LIMIT: std::time::Duration = std::time::Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Client,
    Runtime,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload {
    Text(String),
    Binary(Vec<u8>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub direction: Direction,
    pub connection_id: String,
    pub payload: Payload,
}
impl Frame {
    pub fn encode(&self) -> Option<Vec<u8>> {
        let connection = self.connection_id.as_bytes();
        let (encoding, payload): (u8, &[u8]) = match &self.payload {
            Payload::Text(s) => (1, s.as_bytes()),
            Payload::Binary(b) => (2, b),
        };
        if connection.is_empty() || connection.len() > 512 || payload.len() > MAX_PAYLOAD {
            return None;
        }
        let mut out = Vec::with_capacity(9 + connection.len() + payload.len());
        out.extend_from_slice(b"ZUSE");
        out.extend_from_slice(&[
            1,
            match self.direction {
                Direction::Client => 1,
                Direction::Runtime => 2,
            },
            encoding,
        ]);
        out.extend_from_slice(&(connection.len() as u16).to_be_bytes());
        out.extend_from_slice(connection);
        out.extend_from_slice(payload);
        Some(out)
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 9 || &bytes[..4] != b"ZUSE" || bytes[4] != 1 {
            return None;
        }
        let direction = match bytes[5] {
            1 => Direction::Client,
            2 => Direction::Runtime,
            _ => return None,
        };
        let len = u16::from_be_bytes([bytes[7], bytes[8]]) as usize;
        if len == 0 || len > 512 || bytes.len() < 9 + len || bytes.len() - 9 - len > MAX_PAYLOAD {
            return None;
        }
        let connection_id = std::str::from_utf8(&bytes[9..9 + len]).ok()?.to_owned();
        let body = &bytes[9 + len..];
        let payload = match bytes[6] {
            1 => Payload::Text(std::str::from_utf8(body).ok()?.to_owned()),
            2 => Payload::Binary(body.to_vec()),
            _ => return None,
        };
        Some(Self {
            direction,
            connection_id,
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_runtime_wire_is_exact_and_payload_remains_opaque() {
        // Original nine-byte header, network-order ID length, UTF-8 ID, opaque bytes.
        let bytes = b"ZUSE\x01\x02\x02\x00\x03c-1\x00\xff\x12";
        let frame = Frame::decode(bytes).unwrap();
        assert_eq!(frame.direction, Direction::Runtime);
        assert_eq!(frame.connection_id, "c-1");
        assert_eq!(frame.payload, Payload::Binary(vec![0, 255, 18]));
        assert_eq!(frame.encode().unwrap(), bytes);
        for bad in [
            &bytes[..8],
            b"ZUSE\x02\x02\x02\x00\x03c-1",
            b"ZUSE\x01\x02\x01\x00\x03c-1\xff",
            b"ZUSE\x01\x02\x02\x02\x01",
        ] {
            assert!(Frame::decode(bad).is_none());
        }
    }
}

/// Inference is carried only on the authenticated runtime connection. No HTTP
/// header can assert this connection's computer identity.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct InferenceRequest {
    pub id: String,
    pub token: String,
    pub operation: String,
    pub headers: std::collections::BTreeMap<String, String>,
    pub body: serde_json::Value,
}
#[derive(serde::Serialize, serde::Deserialize)]
pub struct InferenceReply {
    pub id: String,
    pub status: Option<u16>,
    pub data: Vec<u8>,
    pub done: bool,
}
pub const INFERENCE_REQUEST: &str = "inference.request";
pub const INFERENCE_REPLY: &str = "inference.reply";

#[cfg(test)]
mod keepalive_tests {
    use super::*;
    /// INVARIANT: an idle gateway socket is kept alive by ping, never
    /// dropped for silence while both ends answer. Silence must outlast
    /// several ping intervals, or a single delayed pong ends a healthy socket.
    #[test]
    fn silence_outlasts_several_pings() {
        assert!(SILENCE_LIMIT >= PING_EVERY * 3);
        // The edge proxy (Caddy) has no websocket idle limit configured; any
        // hop that adds one must allow at least two pings.
        assert!(PING_EVERY <= std::time::Duration::from_secs(30));
    }
}
