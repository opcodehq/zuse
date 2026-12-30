//! A read-only link to a chat that runs on someone's own computer.
//!
//! The computer keeps one outbound connection to the relay and sends each
//! shared chat over it, sealed with a key that exists only in the link. The
//! relay passes sealed frames on and stores the last one; it can't read them.
//! See `internal-docs/shared-chats.md`.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// WebSocket subprotocol of a computer's connection. The connection is named
/// for the relay, not for sharing: other kinds of traffic get their own ops.
pub const HOST_PROTOCOL: &str = "zuse.relay.v1";
pub const HOST_PATH: &str = "/v1/relay/host";
/// WebSocket subprotocol of a viewer's connection.
pub const VIEW_PROTOCOL: &str = "zuse.shared-chat.v1";

/// The largest sealed frame. Without outputs and files, even long chats are
/// far below it.
pub const MAX_FRAME: usize = 2 * 1024 * 1024;
/// Binary messages carry a piece of at most this much, so neither end of a
/// slow connection has to hold more than one.
pub const PIECE: usize = 64 * 1024;
/// Shared chats one account can have at a time.
pub const MAX_SHARES: usize = 50;

/// How long a new link works, and the longest it can be extended to at a time.
pub const DEFAULT_HOURS: u32 = 24;
pub const MAX_HOURS: u32 = 30 * 24;
/// A link that ran out can still be extended for this long. After that it is
/// removed with its last copy.
pub const KEPT_MS: i64 = 7 * 86_400_000;
/// People one link can be for.
pub const MAX_GUESTS: usize = 50;
/// The longest name a viewer can give, in characters.
pub const MAX_NAME: usize = 60;

/// `kind`, `stream`, `seq`, then the nonce, ciphertext and tag.
pub const HEADER: usize = 1 + 8 + 8;
const SHARE: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// The whole chat as of `seq`.
    Snapshot = 1,
    /// What changed between `seq - 1` and `seq`.
    Delta = 2,
}

/// Where a frame belongs. `stream` is when this run of the sender began, in
/// milliseconds, so places compare: a later run is newer than any earlier one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub kind: Kind,
    pub stream: [u8; 8],
    pub seq: u64,
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER] {
        let mut out = [0; HEADER];
        out[0] = self.kind as u8;
        out[1..9].copy_from_slice(&self.stream);
        out[9..].copy_from_slice(&self.seq.to_be_bytes());
        out
    }
    pub fn decode(frame: &[u8]) -> Option<Self> {
        let header = frame.get(..HEADER)?;
        Some(Self {
            kind: match header[0] {
                1 => Kind::Snapshot,
                2 => Kind::Delta,
                _ => return None,
            },
            stream: header[1..9].try_into().ok()?,
            seq: u64::from_be_bytes(header[9..].try_into().ok()?),
        })
    }
}

/// Binary messages for `body`: whether more follows, then the piece.
pub fn pieces(body: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let last = body.len().div_ceil(PIECE).max(1) - 1;
    (0..=last).map(move |n| {
        let piece = &body[n * PIECE..body.len().min((n + 1) * PIECE)];
        let mut message = Vec::with_capacity(1 + piece.len());
        message.push(u8::from(n < last));
        message.extend_from_slice(piece);
        message
    })
}
/// Whether more follows, and the piece. Only the last may be short, so a frame
/// can't arrive in endless crumbs.
pub fn open_piece(message: &[u8]) -> Option<(bool, &[u8])> {
    let (more, piece) = message.split_first()?;
    match *more {
        1 if piece.len() == PIECE => Some((true, piece)),
        0 if piece.len() <= PIECE => Some((false, piece)),
        _ => None,
    }
}

/// What the relay does with a frame from a computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op {
    /// Pass it to the people watching.
    Live = 1,
    /// A snapshot to keep for when the computer is offline.
    Save = 2,
}

/// What a computer sends in pieces: the op, the share and the sealed frame.
pub fn envelope(op: Op, share: &uuid::Uuid, frame: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + SHARE + frame.len());
    out.push(op as u8);
    out.extend_from_slice(share.as_bytes());
    out.extend_from_slice(frame);
    out
}
pub const ENVELOPE: usize = 1 + SHARE;
/// The op, the share and where the frame starts.
pub fn open_envelope(message: &[u8]) -> Option<(Op, uuid::Uuid, usize)> {
    let op = match message.first()? {
        1 => Op::Live,
        2 => Op::Save,
        _ => return None,
    };
    let share = uuid::Uuid::from_slice(message.get(1..1 + SHARE)?).ok()?;
    Some((op, share, 1 + SHARE))
}

/// Text messages from a computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum FromHost {
    /// Start sending this share. The token proves this computer created it.
    Open {
        share: uuid::Uuid,
        token: String,
    },
    Close {
        share: uuid::Uuid,
    },
}

/// Text messages to a computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToHost {
    /// The share is open, or who is watching changed: a name for each person.
    /// `live` stays true for a moment after the last one leaves.
    Viewers {
        share: uuid::Uuid,
        names: Vec<String>,
        live: bool,
    },
    /// The relay needs a whole snapshot.
    Refresh {
        share: uuid::Uuid,
    },
    Saved {
        share: uuid::Uuid,
    },
    /// Keeping the copy failed; send it again later.
    SaveFailed {
        share: uuid::Uuid,
    },
    /// Sharing has stopped, or the token was wrong.
    Ended {
        share: uuid::Uuid,
    },
    /// A newer message from the relay.
    #[serde(other)]
    Unknown,
}

/// The first message from a viewer, within a few seconds of connecting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub token: String,
    /// The last frame this viewer applied, so a reconnect gets only the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub have: Option<Have>,
    /// What the viewer wants to be called. Without one, the relay asks, unless
    /// the link is for certain people: then their account says who they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Have {
    /// Hex.
    pub stream: String,
    pub seq: u64,
}

/// Text messages to a viewer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ToViewer {
    /// What the frames so far are worth. Sent whenever it changes.
    #[serde(rename_all = "camelCase")]
    State {
        /// The computer is connected.
        online: bool,
        /// The viewer has the chat as it is now.
        current: bool,
        /// Otherwise, when it was like that. Missing when only the viewer
        /// knows: until this message, or longer if it wasn't current before.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_of: Option<i64>,
    },
    /// Come back with a name.
    Name,
    /// The link is for certain people: come back signed in.
    SignIn,
    /// It isn't for this account.
    NotInvited { email: String },
    /// The link ran out. Whoever made it can still extend it.
    Expired,
    /// The link doesn't work: it was stopped, never existed or is wrong.
    Ended,
    /// Too many people are watching, or the link was watched too much today.
    Busy,
}

/// `POST /v1/shared-chats`. The computer makes the id and tokens, so a
/// repeated request after a lost reply creates nothing twice.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Create {
    pub id: uuid::Uuid,
    /// SHA-256 of the token viewers send, as hex.
    pub view_hash: String,
    /// SHA-256 of the token this computer sends, as hex.
    pub host_hash: String,
    /// How long the link works from now.
    pub hours: u32,
    pub audience: Audience,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Created {
    /// The web app's origin. The link is `{origin}/j/{id}#{secret}`.
    pub origin: String,
    pub expires_at: i64,
}

/// `PATCH /v1/shared-chats/{id}`, and what the owner's app asks its computer
/// for: what is left out stays as it is.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Update {
    /// How long the link works from now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hours: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<Audience>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    pub expires_at: i64,
}

/// Who a link opens for. On the computer that made it, a guest is an email
/// address; the server is told a hash of each ([`guest_hash`]), so no list of
/// people is kept there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Audience {
    #[default]
    Anyone,
    People {
        guests: Vec<String>,
    },
}

/// One address on one link, as hex. It differs from link to link, so the same
/// person can't be followed across them.
pub fn guest_hash(share: &uuid::Uuid, email: &str) -> String {
    let email = email.trim().to_lowercase();
    format!("{:x}", Sha256::digest(format!("{share}:{email}")))
}
/// A name as others see it: one line, not too long. `None` when nothing is left.
pub fn viewer_name(name: &str) -> Option<String> {
    let line: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    let words: Vec<&str> = line.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(MAX_NAME).collect();
    (!name.is_empty()).then_some(name)
}
/// Characters that change how the text around them is shown.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

/// What a computer says about sharing one of its chats.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareStatus {
    pub share: Option<Share>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Share {
    pub url: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub audience: Audience,
    /// What the people watching now are called.
    pub watching: Vec<String>,
    /// The computer has this link open at the relay.
    pub connected: bool,
    /// Stop was chosen, and the server has not confirmed it yet.
    pub stopping: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_carry_their_place_and_reject_anything_else() {
        let header = Header {
            kind: Kind::Delta,
            stream: *b"abcdefgh",
            seq: 7,
        };
        let mut frame = header.encode().to_vec();
        frame.extend_from_slice(b"sealed");
        let share = uuid::Uuid::from_u128(9);
        let message = envelope(Op::Save, &share, &frame);
        let (op, id, at) = open_envelope(&message).unwrap();
        assert_eq!((op, id), (Op::Save, share));
        assert_eq!(Header::decode(&message[at..]), Some(header));
        assert_eq!(Header::decode(&frame[..HEADER - 1]), None);
        frame[0] = 9;
        assert_eq!(Header::decode(&frame), None);
        assert_eq!(open_envelope(&[7; 40]), None);
        assert_eq!(open_envelope(&message[..10]), None);
    }

    #[test]
    fn a_large_frame_travels_in_small_pieces() {
        for len in [0, 1, PIECE, PIECE + 1, 3 * PIECE] {
            let body: Vec<u8> = (0..len).map(|n| n as u8).collect();
            let mut joined = Vec::new();
            let messages: Vec<_> = pieces(&body).collect();
            for (n, message) in messages.iter().enumerate() {
                let (more, piece) = open_piece(message).unwrap();
                assert_eq!(more, n + 1 < messages.len());
                joined.extend_from_slice(piece);
            }
            assert_eq!(joined, body);
        }
        assert_eq!(open_piece(&vec![0; PIECE + 2]), None);
        assert_eq!(open_piece(&[]), None);
        assert_eq!(open_piece(&[1, 2, 3]), None);
    }

    #[test]
    fn a_computer_ignores_messages_it_does_not_know() {
        let message: ToHost = serde_json::from_str(r#"{"type":"later","share":1}"#).unwrap();
        assert_eq!(message, ToHost::Unknown);
    }

    #[test]
    fn a_viewers_name_is_one_short_visible_line() {
        assert_eq!(
            viewer_name("  Ada\n Lovelace "),
            Some("Ada Lovelace".into())
        );
        assert_eq!(viewer_name("Ada\u{202e}\u{7}"), Some("Ada".into()));
        assert_eq!(viewer_name("\u{200b} \t"), None);
        assert_eq!(
            viewer_name(&"é".repeat(90)).unwrap().chars().count(),
            MAX_NAME
        );
    }
}
