//! A paired session that outlives any one socket.
//!
//! Each socket is still its own Noise channel with fresh keys. Above that, both
//! sides count the application messages they have delivered and keep what the
//! peer has not acknowledged, so a replacement socket resumes exactly where
//! the old one stopped: nothing is lost, repeated or executed twice.
use crate::{Error, MAX_MESSAGE_BYTES, routes::Route};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Unknown to older hosts, which answer with an ordinary RPC error.
pub const ATTACH_METHOD: &str = "PairedAttach";
pub const ATTACH_ID: u64 = 9_007_199_254_740_991;
pub const CAP_LZ4: &str = "lz4";
pub const CAP_DEFLATE_DICT_V1: &str = "deflate-dict-v1";
pub const CAP_BATCH_NDJSON_V1: &str = "batch-ndjson-v1";
/// How long a host keeps a session with no socket attached.
pub const HOST_HOLD_MS: u64 = 60_000;
/// Clients stop trying before the host gives up, leaving time for one attach.
pub const CLIENT_RESUME_WINDOW_MS: u64 = 50_000;
/// Sending pauses here; a single message may overshoot by its own size.
pub const MAX_UNACKED_BYTES: usize = 8 * 1024 * 1024;
pub const ACK_INTERVAL_MS: u64 = 1_000;
const ACK_EVERY_MESSAGES: u64 = 16;
const ACK_EVERY_BYTES: usize = 256 * 1024;
const COMPRESS_MIN_BYTES: usize = 256;
const DEFLATE_DICT_MIN_BYTES: usize = 64;

const PREFIX: &[u8] = b"\0zuse-paired-session-v1:";
const KIND_ACK: u8 = 0;
const KIND_ROUTES: u8 = 1;
const KIND_END: u8 = 2;
const COMPRESSED: u8 = 1;
const COMPRESSED_DEFLATE_DICT: u8 = 2;

/// Static shared Zuse JSON-RPC and entity vocabulary for per-message deflate.
/// Strictly immutable for `"deflate-dict-v1"` wire compatibility.
const PROTOCOL_DICT: &[u8] = concat!(
    r#"{"jsonrpc":"2.0","id":,"method":"","params":{},"result":{},"error":{"code":,"message":""}}"#,
    r#"StreamChatWatchChatsWatchSessionsWatchSpacesWatchDevicesWatchSidebarPreferencesMutateSendMessage"#,
    r#""chatId":"","deviceId":"","sessionId":"","spaceId":"","workspaceId":"","checkoutId":"","threadId":"","parentChatId":"","messageId":"","partId":"","callId":"","toolCallId":"","#,
    r#""createdAt":"","updatedAt":"","lastMessageAt":"","lastSeenAt":"","startedAt":"","endedAt":"","lastCompletedTurn":"","lastCompletedTurnAt":"","lastUrgentAt":"","#,
    r#""transcript":{"frame":{"append":[]},"reset":[],"contextUsage":{"inputTokens":,"outputTokens":,"cacheReadTokens":,"cacheCreationTokens":,"contextWindow":},"replayBaseline":{}},"#,
    r#""parts":[{"kind":"text","id":"","text":""},{"kind":"tool","id":"","call":{"kind":"exec","command":"","cwd":""},"resolved":true,"output":"","outputRef":"","diffRef":""},{"kind":"reasoning","id":"","text":""}],"#,
    r#""role":"assistant","role":"user","status":"working","status":"idle","status":"awaitingInput","status":"completed","status":"errored","archived":false,"plan":false,"#,
    r#""config":{"harness":"claude-code","harness":"codex","model":"claude-sonnet-4-6","model":"claude-opus-4-6","reasoning":"medium","reasoning":"high","sandbox":"workspace-write","sandbox":"danger-full-access","modelOptions":{}},"#,
    r#""title":"","cwd":"","branch":"","name":"","path":"","oldPath":"","gitDetected":true,"runningSubagents":0,"backgroundTasks":[],"stoppable":false,"outcome":"completed","#,
    r#""pinnedSessionIds":[],"sections":[],"attention":[],"zapperBindings":[],"capabilities":[],"lastMessagePreview":"","awaitingInput":"question","notice":""#,
    r#""diffSummary":[],"files":[],"additions":,"deletions":,"binary":false,"index":"modified","worktree":"modified","complete":true,"truncated":false"#,
)
.as_bytes();

/// Negotiated per-message compression codec for a paired session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Codec {
    #[default]
    None,
    Lz4,
    DeflateDictV1,
}

impl Codec {
    pub fn is_compressed(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn offered_caps() -> Vec<String> {
        vec![CAP_DEFLATE_DICT_V1.into(), CAP_LZ4.into()]
    }

    pub fn negotiate(caps: &[String]) -> Self {
        if caps.iter().any(|cap| cap == CAP_DEFLATE_DICT_V1) {
            Self::DeflateDictV1
        } else if caps.iter().any(|cap| cap == CAP_LZ4) {
            Self::Lz4
        } else {
            Self::None
        }
    }

    pub fn as_caps(self) -> Vec<String> {
        match self {
            Self::DeflateDictV1 => vec![CAP_DEFLATE_DICT_V1.into()],
            Self::Lz4 => vec![CAP_LZ4.into()],
            Self::None => Vec::new(),
        }
    }
}

pub fn supports_batch(caps: &[String]) -> bool {
    caps.iter().any(|cap| cap == CAP_BATCH_NDJSON_V1)
}

pub fn offered_attach_caps() -> Vec<String> {
    let mut caps = Codec::offered_caps();
    caps.push(CAP_BATCH_NDJSON_V1.into());
    caps
}

pub fn negotiated_reply_caps(codec: Codec, batch: bool) -> Vec<String> {
    let mut caps = codec.as_caps();
    if batch {
        caps.push(CAP_BATCH_NDJSON_V1.into());
    }
    caps
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachRequest {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub received: u64,
    #[serde(default)]
    pub caps: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachReply {
    pub session: String,
    pub resumed: bool,
    pub received: u64,
    #[serde(default)]
    pub caps: Vec<String>,
    #[serde(default)]
    pub engine_info: Option<serde_json::Value>,
    #[serde(default)]
    pub routes: Vec<Route>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Control {
    Ack(u64),
    Routes(Vec<Route>),
    /// The host ended this session; resuming cannot succeed.
    End,
}
pub fn ack_frame(received: u64) -> Vec<u8> {
    let mut frame = control_header(KIND_ACK);
    frame.extend_from_slice(&received.to_be_bytes());
    frame
}
pub fn routes_frame(routes: &[Route]) -> Result<Vec<u8>, Error> {
    let mut frame = control_header(KIND_ROUTES);
    frame.extend(serde_json::to_vec(routes).map_err(|_| Error::Framing)?);
    Ok(frame)
}
pub fn end_frame() -> Vec<u8> {
    control_header(KIND_END)
}
fn control_header(kind: u8) -> Vec<u8> {
    let mut frame = Vec::with_capacity(PREFIX.len() + 9);
    frame.extend_from_slice(PREFIX);
    frame.push(kind);
    frame
}
pub fn parse_control(payload: &[u8]) -> Result<Option<Control>, Error> {
    let Some(body) = payload.strip_prefix(PREFIX) else {
        return Ok(None);
    };
    match body.split_first() {
        Some((&KIND_ACK, count)) => Ok(Some(Control::Ack(u64::from_be_bytes(
            count.try_into().map_err(|_| Error::Framing)?,
        )))),
        Some((&KIND_ROUTES, json)) => Ok(Some(Control::Routes(
            serde_json::from_slice(json).map_err(|_| Error::Framing)?,
        ))),
        Some((&KIND_END, [])) => Ok(Some(Control::End)),
        _ => Err(Error::Framing),
    }
}

/// Ciphertext cannot be compressed, so this runs before `seal`. Application
/// JSON never starts with the marker byte, and each message stands alone so
/// one message's contents cannot influence another's size.
pub fn encode_message(message: &[u8], compress: bool) -> Vec<u8> {
    encode_message_with_codec(message, if compress { Codec::Lz4 } else { Codec::None })
}

/// Encode an application message with a negotiated per-message codec.
/// Each compressed message stands alone so replay during session resume never
/// depends on prior socket state.
pub fn encode_message_with_codec(message: &[u8], codec: Codec) -> Vec<u8> {
    match codec {
        Codec::None => message.to_vec(),
        Codec::Lz4 => {
            if message.len() >= COMPRESS_MIN_BYTES {
                let body = lz4_flex::block::compress_prepend_size(message);
                if body.len() + 1 < message.len() {
                    let mut encoded = Vec::with_capacity(body.len() + 1);
                    encoded.push(COMPRESSED);
                    encoded.extend_from_slice(&body);
                    return encoded;
                }
            }
            message.to_vec()
        }
        Codec::DeflateDictV1 => encode_deflate_dict(message).unwrap_or_else(|| message.to_vec()),
    }
}

fn encode_deflate_dict(message: &[u8]) -> Option<Vec<u8>> {
    if message.len() < DEFLATE_DICT_MIN_BYTES || message.len() > u32::MAX as usize {
        return None;
    }
    let mut compressor = Compress::new(Compression::default(), false);
    compressor.set_dictionary(PROTOCOL_DICT).ok()?;
    let mut encoded = Vec::with_capacity(5 + message.len() / 2);
    encoded.push(COMPRESSED_DEFLATE_DICT);
    encoded.extend_from_slice(&(message.len() as u32).to_le_bytes());
    let mut pos = 0usize;
    loop {
        encoded.reserve(message.len().saturating_sub(pos).max(64));
        let in_before = compressor.total_in() as usize;
        let out_before = encoded.len();
        let status = compressor
            .compress_vec(&message[pos..], &mut encoded, FlushCompress::Finish)
            .ok()?;
        let consumed = (compressor.total_in() as usize).saturating_sub(in_before);
        pos += consumed;
        match status {
            Status::StreamEnd => return (encoded.len() < message.len()).then_some(encoded),
            Status::Ok | Status::BufError => {
                if consumed == 0 && encoded.len() == out_before {
                    return None;
                }
            }
        }
    }
}

fn read_expected_size(body: &[u8]) -> Result<(usize, &[u8]), Error> {
    let size: [u8; 4] = body
        .get(..4)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(Error::Framing)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > MAX_MESSAGE_BYTES {
        return Err(Error::Limit);
    }
    Ok((size, &body[4..]))
}

pub fn decode_message(encoded: Vec<u8>) -> Result<Vec<u8>, Error> {
    let Some((&first, body)) = encoded.split_first() else {
        return Ok(encoded);
    };
    match first {
        COMPRESSED => {
            let (size, rest) = read_expected_size(body)?;
            lz4_flex::block::decompress(rest, size).map_err(|_| Error::Framing)
        }
        COMPRESSED_DEFLATE_DICT => decode_deflate_dict(body),
        _ => Ok(encoded),
    }
}

fn decode_deflate_dict(body: &[u8]) -> Result<Vec<u8>, Error> {
    let (expected, input) = read_expected_size(body)?;
    let mut decompressor = Decompress::new(false);
    decompressor
        .set_dictionary(PROTOCOL_DICT)
        .map_err(|_| Error::Framing)?;
    let mut out = Vec::with_capacity(expected.min(64 * 1024));
    let mut pos = 0usize;
    loop {
        let remaining = (MAX_MESSAGE_BYTES + 1).saturating_sub(out.len());
        if remaining == 0 {
            return Err(Error::Limit);
        }
        let chunk = remaining.min(out.capacity().max(256)).min(64 * 1024);
        out.reserve(chunk);
        let in_before = decompressor.total_in() as usize;
        let out_before = out.len();
        let status = decompressor
            .decompress_vec(&input[pos..], &mut out, FlushDecompress::Finish)
            .map_err(|_| Error::Framing)?;
        let consumed = (decompressor.total_in() as usize).saturating_sub(in_before);
        pos += consumed;
        if out.len() > MAX_MESSAGE_BYTES {
            return Err(Error::Limit);
        }
        match status {
            Status::StreamEnd => {
                if pos != input.len() || out.len() != expected {
                    return Err(Error::Framing);
                }
                return Ok(out);
            }
            Status::Ok | Status::BufError => {
                if consumed == 0 && out.len() == out_before {
                    return Err(Error::Framing);
                }
            }
        }
    }
}

/// One direction's retransmission buffer plus the other's delivery count.
#[derive(Default)]
pub struct Resume {
    sent: VecDeque<Vec<u8>>,
    base: u64,
    buffered: usize,
    received: u64,
    acknowledged: u64,
    bytes_since_ack: usize,
}
impl Resume {
    pub fn can_send(&self) -> bool {
        self.buffered < MAX_UNACKED_BYTES
    }
    pub fn buffered(&self) -> usize {
        self.buffered
    }
    pub fn received(&self) -> u64 {
        self.received
    }
    fn next_seq(&self) -> u64 {
        self.base + self.sent.len() as u64
    }
    pub fn record_sent(&mut self, wire: Vec<u8>) {
        self.buffered += wire.len();
        self.sent.push_back(wire);
    }
    /// The peer's count may only move within what was actually sent.
    pub fn acknowledge(&mut self, received: u64) -> Result<(), Error> {
        if received < self.base || received > self.next_seq() {
            return Err(Error::Framing);
        }
        while self.base < received {
            if let Some(wire) = self.sent.pop_front() {
                self.buffered -= wire.len();
            }
            self.base += 1;
        }
        Ok(())
    }
    /// Count one delivered message; returns an acknowledgement when one is due.
    pub fn record_received(&mut self, bytes: usize) -> Option<Vec<u8>> {
        self.received += 1;
        self.bytes_since_ack += bytes;
        (self.received - self.acknowledged >= ACK_EVERY_MESSAGES
            || self.bytes_since_ack >= ACK_EVERY_BYTES)
            .then(|| self.take_ack())
    }
    /// An acknowledgement for the idle timer, when anything is outstanding.
    pub fn pending_ack(&mut self) -> Option<Vec<u8>> {
        (self.received > self.acknowledged).then(|| self.take_ack())
    }
    fn take_ack(&mut self) -> Vec<u8> {
        self.acknowledged = self.received;
        self.bytes_since_ack = 0;
        ack_frame(self.received)
    }
    /// Everything the peer has not seen, in order, after it reports its count.
    pub fn rewind(&mut self, peer_received: u64) -> Result<Vec<Vec<u8>>, Error> {
        self.acknowledge(peer_received)?;
        self.acknowledged = self.received;
        Ok(self.sent.iter().cloned().collect())
    }
}

pub fn generate_session_id() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ends of a link compress with this dictionary, and they may run
    /// different versions: any edit, even a rename inside it, breaks every
    /// message between them.
    #[test]
    fn the_protocol_dictionary_never_changes() {
        let fnv = PROTOCOL_DICT
            .iter()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
            });
        assert_eq!((PROTOCOL_DICT.len(), fnv), (1748, 0xe8ce_9f5b_cf4d_9d5d));
    }

    #[test]
    fn a_replacement_socket_gets_exactly_the_missing_messages() {
        let mut host = Resume::default();
        for index in 0..5u8 {
            host.record_sent(vec![index]);
        }
        host.acknowledge(1).unwrap();
        assert_eq!(host.rewind(3).unwrap(), vec![vec![3], vec![4]]);
        assert_eq!(host.buffered(), 2);
        assert_eq!(host.rewind(3).unwrap().len(), 2);
    }

    #[test]
    fn hostile_compressed_sizes_are_bounded() {
        for tag in [COMPRESSED, COMPRESSED_DEFLATE_DICT] {
            let mut bomb = vec![tag];
            bomb.extend_from_slice(&u32::MAX.to_le_bytes());
            assert!(matches!(decode_message(bomb), Err(Error::Limit)));
            assert!(decode_message(vec![tag, 1]).is_err());
            let mut lying = vec![tag];
            lying.extend_from_slice(&64u32.to_le_bytes());
            lying.extend_from_slice(&[0xff; 8]);
            assert!(decode_message(lying).is_err());
        }

        // Valid raw deflate stream declaring 64 bytes that actually expands to 512 bytes.
        let big = vec![b'a'; 512];
        let full = encode_message_with_codec(&big, Codec::DeflateDictV1);
        assert_eq!(full[0], COMPRESSED_DEFLATE_DICT);
        let mut wrong_len = full.clone();
        wrong_len[1..5].copy_from_slice(&64u32.to_le_bytes());
        assert!(matches!(decode_message(wrong_len), Err(Error::Framing)));

        // Valid raw deflate stream expanding past MAX_MESSAGE_BYTES is rejected with Limit.
        let oversized = vec![b'z'; MAX_MESSAGE_BYTES + 128];
        let mut comp = Compress::new(Compression::default(), false);
        comp.set_dictionary(PROTOCOL_DICT).unwrap();
        let mut bomb = vec![COMPRESSED_DEFLATE_DICT];
        bomb.extend_from_slice(&(64u32).to_le_bytes());
        let mut pos = 0;
        loop {
            bomb.reserve(4096);
            let before = comp.total_in() as usize;
            let status = comp
                .compress_vec(&oversized[pos..], &mut bomb, FlushCompress::Finish)
                .unwrap();
            pos += (comp.total_in() as usize) - before;
            if status == Status::StreamEnd {
                break;
            }
        }
        assert!(matches!(decode_message(bomb), Err(Error::Limit)));
    }

    #[test]
    fn codec_negotiation_prefers_deflate_dict_and_falls_back_to_lz4() {
        assert_eq!(
            Codec::negotiate(&Codec::offered_caps()),
            Codec::DeflateDictV1
        );
        assert_eq!(Codec::negotiate(&[CAP_LZ4.into()]), Codec::Lz4);
        assert_eq!(Codec::negotiate(&[]), Codec::None);
        assert_eq!(Codec::DeflateDictV1.as_caps(), vec![CAP_DEFLATE_DICT_V1]);
        assert_eq!(Codec::Lz4.as_caps(), vec![CAP_LZ4]);
        assert!(Codec::None.as_caps().is_empty());
    }

    #[test]
    fn deflate_dict_v1_beats_lz4_and_stays_stateless_across_messages() {
        // Small protocol message below LZ4's 256 B cutoff still compresses with dict.
        let small = br#"{"jsonrpc":"2.0","id":42,"method":"WatchSessions","params":{"workspaceId":"ws-123","deviceId":"dev-abc"}}"#;
        let lz4_small = encode_message_with_codec(small, Codec::Lz4);
        let dict_small = encode_message_with_codec(small, Codec::DeflateDictV1);
        assert_eq!(lz4_small.len(), small.len(), "LZ4 skips <256B frames");
        assert!(dict_small.len() < small.len());
        assert_eq!(dict_small[0], COMPRESSED_DEFLATE_DICT);
        assert_eq!(decode_message(dict_small.clone()).unwrap(), small);

        // Realistic multi-entry StreamChat payload.
        let stream_payload = br#"{"jsonrpc":"2.0","result":{"chatId":"c-1","deviceId":"d-1","sessionId":"s-1","status":"working","transcript":{"frame":{"append":[{"id":"m1","role":"assistant","parts":[{"kind":"text","id":"p1","text":"Reading the workspace layout and status cache implementation."},{"kind":"tool","id":"p2","call":{"kind":"exec","command":"cargo test --offline -p zuse-remote"},"resolved":true,"outputRef":"s-1/out-1"}]}]},"contextUsage":{"inputTokens":12450,"outputTokens":410,"cacheReadTokens":9800}},"config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":"medium","sandbox":"workspace-write"}}}"#;
        let raw_len = stream_payload.len();
        let lz4_wire = encode_message_with_codec(stream_payload, Codec::Lz4);
        let dict_wire = encode_message_with_codec(stream_payload, Codec::DeflateDictV1);
        let vs_raw = 100.0 * (1.0 - dict_wire.len() as f64 / raw_len as f64);
        let vs_lz4 = 100.0 * (1.0 - dict_wire.len() as f64 / lz4_wire.len() as f64);
        println!(
            "MEASURED_PR6 raw={} lz4={} deflate_dict={} vs_raw={:.1}% vs_lz4={:.1}%",
            raw_len,
            lz4_wire.len(),
            dict_wire.len(),
            vs_raw,
            vs_lz4
        );
        assert!(
            vs_raw > 50.0,
            "expected >50% reduction vs raw, got {vs_raw:.1}%"
        );
        assert!(dict_wire.len() < lz4_wire.len());
        // Encoding the same message independently produces byte-identical frames (stateless for Resume).
        assert_eq!(
            dict_wire,
            encode_message_with_codec(stream_payload, Codec::DeflateDictV1)
        );
        assert_eq!(decode_message(dict_wire).unwrap(), stream_payload);
        assert_eq!(decode_message(lz4_wire).unwrap(), stream_payload);

        // Tiny (<64 B) and incompressible data stay uncompressed cleanly.
        let tiny = br#"{"id":1,"ok":{}}"#;
        assert_eq!(encode_message_with_codec(tiny, Codec::DeflateDictV1), tiny);
        let random_like: Vec<u8> = (0..300u16).map(|i| ((i * 73 + 19) % 251) as u8).collect();
        let kept = encode_message_with_codec(&random_like, Codec::DeflateDictV1);
        assert!(kept.len() <= random_like.len());
        assert_eq!(decode_message(kept).unwrap(), random_like);
    }

    #[test]
    fn batch_capability_negotiation_and_multi_frame_compression() {
        let offered = offered_attach_caps();
        assert!(supports_batch(&offered));
        assert!(!supports_batch(&Codec::offered_caps()));
        assert_eq!(
            negotiated_reply_caps(Codec::DeflateDictV1, true),
            vec![CAP_DEFLATE_DICT_V1, CAP_BATCH_NDJSON_V1]
        );
        assert_eq!(negotiated_reply_caps(Codec::Lz4, false), vec![CAP_LZ4]);

        let burst: Vec<String> = (0..20)
            .map(|i| {
                format!(
                    r#"{{"id":7,"item":{{"seq":{i},"chatId":"chat-1","deviceId":"dev-1","status":"working","text":"Streaming chunk {i} over paired session"}}}}"#
                )
            })
            .collect();
        // Per-frame overhead includes Noise AEAD tag (16 B) + length/compression header.
        let unbatched_wire: usize = burst
            .iter()
            .map(|msg| encode_message_with_codec(msg.as_bytes(), Codec::DeflateDictV1).len() + 16)
            .sum();
        let batched_payload = burst.join("\n");
        let batched_wire =
            encode_message_with_codec(batched_payload.as_bytes(), Codec::DeflateDictV1).len() + 16;
        let saved = 100.0 * (1.0 - batched_wire as f64 / unbatched_wire as f64);
        println!(
            "MEASURED_PR12_PAIRED_BATCH unbatched_wire={unbatched_wire} batched_wire={batched_wire} saved={saved:.1}%"
        );
        assert!(batched_wire * 2 < unbatched_wire);
        let decoded = decode_message(encode_message_with_codec(
            batched_payload.as_bytes(),
            Codec::DeflateDictV1,
        ))
        .unwrap();
        let lines: Vec<&str> = std::str::from_utf8(&decoded).unwrap().lines().collect();
        assert_eq!(lines.len(), burst.len());
    }
}
