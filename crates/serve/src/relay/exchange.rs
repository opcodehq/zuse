//! One HTTP request of an app and its reply, over the connection a computer
//! dialed in with. Both ends use this.
use axum::body::Bytes;
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;
use tokio::time::timeout;

/// Well under the largest message either end takes.
const PIECE: usize = 32 * 1024;
/// Pings pass in between, so silence means the other end is gone.
const SILENCE: Duration = Duration::from_secs(75);
const SEND: Duration = Duration::from_secs(30);

pub(super) enum Frame {
    Head(String),
    Body(Bytes),
    /// Keeps the connection open while the other end works.
    Alive,
}
pub(super) async fn write<S>(to: &mut S, head: &impl Serialize, body: Bytes) -> Option<()>
where
    S: Sink<Frame> + Unpin,
{
    let head = serde_json::to_string(head).ok()?;
    let mut send = async |frame| timeout(SEND, to.send(frame)).await.ok()?.ok();
    send(Frame::Head(head)).await?;
    for at in (0..body.len()).step_by(PIECE) {
        send(Frame::Body(body.slice(at..body.len().min(at + PIECE)))).await?;
    }
    send(Frame::Body(Bytes::new())).await
}
pub(super) async fn read<S, H>(from: &mut S, limit: usize) -> Option<(H, Bytes)>
where
    S: Stream<Item = Option<Frame>> + Unpin,
    H: DeserializeOwned,
{
    let (mut head, mut body) = (None, Vec::new());
    loop {
        match timeout(SILENCE, from.next()).await.ok()??? {
            Frame::Head(text) if head.is_none() => head = Some(serde_json::from_str(&text).ok()?),
            Frame::Body(piece) if piece.is_empty() => return Some((head?, body.into())),
            Frame::Body(piece) if head.is_some() && body.len() + piece.len() <= limit => {
                body.extend_from_slice(&piece);
            }
            Frame::Alive => {}
            _ => return None,
        }
    }
}
