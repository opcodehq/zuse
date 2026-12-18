//! Reads must continue while a large response drains over a slow downlink.
use axum::extract::ws::Message;
use futures::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Compression {
    None,
    Gzip,
    DeflateStream,
}

struct Encoder {
    mode: Compression,
    stream: Option<zuse_rpc::deflate_stream::DeflateStreamEncoder>,
}
impl Encoder {
    fn new(mode: Compression) -> Self {
        Self { mode, stream: None }
    }
    async fn encode(mut self, data: String) -> Result<(Self, Message), ()> {
        if self.mode == Compression::None || data.len() < 256 {
            return Ok((self, Message::Text(data.into())));
        }
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            if self.mode == Compression::DeflateStream {
                // Every frame ends on a completed sync flush, so the receiver can
                // decode it without the next one. The dictionary never crosses
                // connections.
                let bytes = self
                    .stream
                    .get_or_insert_with(zuse_rpc::deflate_stream::DeflateStreamEncoder::new)
                    .encode(data.as_bytes())?;
                Ok((self, Message::Binary(bytes.into())))
            } else {
                let mut encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(data.as_bytes()).map_err(|_| ())?;
                let bytes = encoder.finish().map_err(|_| ())?;
                let message = if bytes.len() < data.len() {
                    Message::Binary(bytes.into())
                } else {
                    Message::Text(data.into())
                };
                Ok((self, message))
            }
        })
        .await
        .map_err(|_| ())?
    }
}

pub(crate) async fn exchange<W, R, E>(
    writer: W,
    reader: R,
    outgoing: mpsc::Receiver<zuse_rpc::OutputFrame>,
    incoming: mpsc::Sender<String>,
    compression: Compression,
    transfer_notices: bool,
) where
    W: Sink<Message> + Unpin,
    R: Stream<Item = Result<Message, E>> + Unpin,
{
    exchange_with_actor(
        writer,
        reader,
        outgoing,
        incoming,
        compression,
        transfer_notices,
        None,
    )
    .await
}
pub(crate) async fn exchange_with_actor<W, R, E>(
    mut writer: W,
    mut reader: R,
    mut outgoing: mpsc::Receiver<zuse_rpc::OutputFrame>,
    incoming: mpsc::Sender<String>,
    compression: Compression,
    transfer_notices: bool,
    actor: Option<tokio_util::sync::CancellationToken>,
) where
    W: Sink<Message> + Unpin,
    R: Stream<Item = Result<Message, E>> + Unpin,
{
    let (control, mut controls) = mpsc::channel(4);
    let write = async {
        let mut encoder = Encoder::new(compression);
        let mut pending = None;
        loop {
            let mut held = Vec::new();
            let message = tokio::select! { biased;
                _=async {if let Some(actor)=&actor {actor.cancelled().await}else{std::future::pending::<()>().await}}=>{
                    let _=writer.send(Message::Close(Some(axum::extract::ws::CloseFrame{code:1008,reason:"workspace_actor_changed".into()}))).await;
                    return;
                },
                control = controls.recv() => match control {
                    Some(message) => message,
                    None => return,
                },
                data = async { match pending.take() { Some(frame) => Some(frame), None => outgoing.recv().await } } => match data {
                    Some(mut frame) => {
                        let mut data = std::mem::take(&mut frame.text);
                        held.push(frame);
                        // Batch already-ready envelopes without delaying the
                        // first text or control response for a timer.
                        if compression != Compression::None {
                            while data.len() < 32 * 1024 {
                                let Ok(next) = outgoing.try_recv() else { break; };
                                if data.len() + next.len() + 1 > 64 * 1024 { pending = Some(next); break; }
                                data.push('\n');
                                data.push_str(&next);
                                held.push(next);
                            }
                        }
                        match encoder.encode(data).await {
                        Ok((next, message)) => { encoder = next; message },
                        Err(()) => return,
                        }
                    },
                    None => return,
                },
            };
            let encoded_bytes = match &message {
                Message::Text(text) => text.len(),
                Message::Binary(bytes) => bytes.len(),
                _ => 0,
            };
            if transfer_notices
                && encoded_bytes >= zuse_protocol::rpc_probe::TRANSFER_NOTICE_THRESHOLD
            {
                let notice =
                    Message::Text(format!(r#"{{"id":0,"transportBytes":{encoded_bytes}}}"#).into());
                if writer.send(notice).await.is_err() {
                    return;
                }
            }
            if writer.send(message).await.is_err() {
                return;
            }
            drop(held);
        }
    };
    let read = async {
        while let Some(Ok(message)) = reader.next().await {
            match message {
                Message::Text(data) => {
                    if incoming.send(data.to_string()).await.is_err() {
                        return;
                    }
                }
                Message::Ping(data) => {
                    if control.send(Message::Pong(data)).await.is_err() {
                        return;
                    }
                }
                Message::Close(_) => return,
                _ => {}
            }
        }
    };
    // Ending either half retires both. Never resume a partially written frame.
    tokio::select! { _ = write => {}, _ = read => {} }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A large frame that compresses poorly must still decode on its own. The
    /// browser waits for each frame in order, so a tail held back until the next
    /// frame stalled the socket until its decode deadline closed it.
    #[tokio::test]
    async fn each_deflate_frame_decodes_without_the_next_one() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut noisy = String::with_capacity(3_000_000);
        while noisy.len() < 3_000_000 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            noisy.push_str(&format!("{{\"id\":\"{seed:016x}\"}},"));
        }
        let frames = [noisy, "x".repeat(500), "small".repeat(80)];
        let mut encoder = Encoder::new(Compression::DeflateStream);
        let mut decoder = zuse_rpc::deflate_stream::DeflateStreamDecoder::new(16 * 1024 * 1024);
        for frame in frames {
            let (next, message) = encoder.encode(frame.clone()).await.unwrap();
            encoder = next;
            let Message::Binary(bytes) = message else {
                panic!("expected a compressed frame");
            };
            assert_eq!(decoder.decode(&bytes).unwrap(), frame.as_bytes());
        }
    }
}
