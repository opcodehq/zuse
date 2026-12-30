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
/// The largest model request a computer relays. Every hop between the agent
/// and the server uses this value: with a smaller one of its own, a hop refuses
/// a request the others allow, and the chat fails on every later message,
/// because the history is sent again. Leaves room for the message around it.
pub const INFERENCE_LIMIT: usize = MAX_PAYLOAD - 64 * 1024;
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
/// `{"type":"inference.cancel","id":…}`, computer to server: nobody reads the
/// replies to that request any more. A server from before it ignores it.
pub const INFERENCE_CANCEL: &str = "inference.cancel";

/// Magic prefix for raw binary stream multiplexing over the cloud gateway
/// (distinct from `ZD` deflate frames and `ZUSE` outer gateway envelopes).
pub const BINARY_TUNNEL_MAGIC: &[u8; 2] = b"ZP";
pub const BINARY_TUNNEL_MAX_CHUNK: usize = 64 * 1024;

/// Explicit loopback targets permitted over the binary gateway tunnel.
/// Clients can never dial arbitrary hosts or ports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BinaryTunnelTarget {
    /// Poof interactive HTTP/WebSocket control proxy (`control.py`).
    PoofControl = 1,
    /// Poof direct video stream server (`zuse-display`), bypassing Python.
    PoofDisplay = 2,
}

impl BinaryTunnelTarget {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::PoofControl),
            2 => Some(Self::PoofDisplay),
            _ => None,
        }
    }

    pub fn loopback_port(self) -> u16 {
        match self {
            Self::PoofControl => 6912,
            Self::PoofDisplay => 6901,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BinaryTunnelFrame {
    Open {
        stream_id: u32,
        target: BinaryTunnelTarget,
    },
    Data {
        stream_id: u32,
        payload: Vec<u8>,
    },
    Close {
        stream_id: u32,
    },
}

impl BinaryTunnelFrame {
    pub fn encode(&self) -> Option<Vec<u8>> {
        match self {
            Self::Open { stream_id, target } => {
                let mut out = Vec::with_capacity(9);
                out.extend_from_slice(BINARY_TUNNEL_MAGIC);
                out.push(1); // version
                out.push(1); // op = Open
                out.extend_from_slice(&stream_id.to_be_bytes());
                out.push(*target as u8);
                Some(out)
            }
            Self::Data { stream_id, payload } => {
                if payload.len() > BINARY_TUNNEL_MAX_CHUNK {
                    return None;
                }
                let mut out = Vec::with_capacity(8 + payload.len());
                out.extend_from_slice(BINARY_TUNNEL_MAGIC);
                out.push(1); // version
                out.push(2); // op = Data
                out.extend_from_slice(&stream_id.to_be_bytes());
                out.extend_from_slice(payload);
                Some(out)
            }
            Self::Close { stream_id } => {
                let mut out = Vec::with_capacity(8);
                out.extend_from_slice(BINARY_TUNNEL_MAGIC);
                out.push(1); // version
                out.push(3); // op = Close
                out.extend_from_slice(&stream_id.to_be_bytes());
                Some(out)
            }
        }
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 8 || &bytes[..2] != BINARY_TUNNEL_MAGIC || bytes[2] != 1 {
            return None;
        }
        let op = bytes[3];
        let stream_id = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let body = &bytes[8..];
        match op {
            1 if body.len() == 1 => Some(Self::Open {
                stream_id,
                target: BinaryTunnelTarget::from_byte(body[0])?,
            }),
            2 if body.len() <= BINARY_TUNNEL_MAX_CHUNK => Some(Self::Data {
                stream_id,
                payload: body.to_vec(),
            }),
            3 if body.is_empty() => Some(Self::Close { stream_id }),
            _ => None,
        }
    }
}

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

    #[test]
    fn binary_tunnel_frame_round_trips_and_rejects_invalid_inputs() {
        for frame in [
            BinaryTunnelFrame::Open {
                stream_id: 7,
                target: BinaryTunnelTarget::PoofControl,
            },
            BinaryTunnelFrame::Open {
                stream_id: 8,
                target: BinaryTunnelTarget::PoofDisplay,
            },
            BinaryTunnelFrame::Data {
                stream_id: 7,
                payload: vec![0, 1, 2, 255],
            },
            BinaryTunnelFrame::Close { stream_id: 7 },
        ] {
            let wire = frame.encode().unwrap();
            assert!(wire.starts_with(BINARY_TUNNEL_MAGIC));
            assert_eq!(BinaryTunnelFrame::decode(&wire), Some(frame));
        }
        assert!(BinaryTunnelFrame::decode(b"ZD\x01\x01\x00\x00\x00\x01\x01").is_none());
        assert!(BinaryTunnelFrame::decode(b"ZP\x01\x01\x00\x00\x00\x01\x99").is_none());
        assert!(
            BinaryTunnelFrame::Data {
                stream_id: 1,
                payload: vec![0; BINARY_TUNNEL_MAX_CHUNK + 1],
            }
            .encode()
            .is_none()
        );
    }
}
