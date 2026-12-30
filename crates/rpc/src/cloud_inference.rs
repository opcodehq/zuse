//! A bounded process-local bridge to each authenticated runtime socket.
use crate::RpcError;
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
};
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::cloud_gateway::{InferenceReply, InferenceRequest};
pub(crate) struct Pending {
    pub request: InferenceRequest,
    pub replies: mpsc::Sender<InferenceReply>,
    /// Ends when the reader is through: `Ok` once it has the whole reply, an
    /// error when it went away before that.
    pub reader: oneshot::Receiver<()>,
}
/// The replies to one request. Dropped before the last one, it tells the
/// server, through the runtime socket, that nobody reads them any more: the
/// server then cuts the model's request instead of paying for the rest of it.
pub struct Replies {
    frames: mpsc::Receiver<InferenceReply>,
    whole: Option<oneshot::Sender<()>>,
}
impl Replies {
    pub async fn recv(&mut self) -> Option<InferenceReply> {
        let reply = self.frames.recv().await;
        if reply.as_ref().is_some_and(|reply| reply.done)
            && let Some(whole) = self.whole.take()
        {
            let _ = whole.send(());
        }
        reply
    }
}
static CHANNELS: OnceLock<Mutex<HashMap<String, mpsc::Sender<Pending>>>> = OnceLock::new();
fn channels() -> &'static Mutex<HashMap<String, mpsc::Sender<Pending>>> {
    CHANNELS.get_or_init(Default::default)
}
/// Bumped whenever a runtime socket attaches, so a request made before the
/// socket is up (a new computer's first turn arrives by long-poll) waits for it.
fn attached() -> &'static tokio::sync::watch::Sender<u64> {
    static ATTACHED: OnceLock<tokio::sync::watch::Sender<u64>> = OnceLock::new();
    ATTACHED.get_or_init(|| tokio::sync::watch::channel(0).0)
}
/// Reply frames buffered for one request while its consumer catches up. The
/// socket reader cannot wait on one consumer, so this is the computer's slack:
/// about 8 MiB at the gateway's 16 KiB frames, far above any one reply, so a
/// consumer that is only slow never loses its stream.
pub(crate) const REPLY_FRAMES: usize = 512;
/// How long a request waits for the runtime socket to attach or reattach.
const ATTACH_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
pub(crate) struct Connection {
    workspace: String,
    sender: mpsc::Sender<Pending>,
}
pub(crate) fn connect(workspace: &str) -> (Connection, mpsc::Receiver<Pending>) {
    let (tx, rx) = mpsc::channel(4);
    channels()
        .lock()
        .unwrap()
        .insert(workspace.into(), tx.clone());
    attached().send_modify(|count| *count += 1);
    (
        Connection {
            workspace: workspace.into(),
            sender: tx,
        },
        rx,
    )
}
impl Drop for Connection {
    fn drop(&mut self) {
        let mut channels = channels().lock().unwrap();
        if channels
            .get(&self.workspace)
            .is_some_and(|s| s.same_channel(&self.sender))
        {
            channels.remove(&self.workspace);
        }
    }
}
/// Sends one inference request over this workspace's runtime socket. When
/// the socket is not attached yet (or is reattaching), waits up to
/// [`ATTACH_WAIT`] for it instead of failing the turn at once.
pub async fn request(workspace: &str, request: InferenceRequest) -> Result<Replies, RpcError> {
    let mut changes = attached().subscribe();
    let deadline = tokio::time::Instant::now() + ATTACH_WAIT;
    let tx = loop {
        let open = channels()
            .lock()
            .unwrap()
            .get(workspace)
            .filter(|tx| !tx.is_closed())
            .cloned();
        if let Some(tx) = open {
            break tx;
        }
        match tokio::time::timeout_at(deadline, changes.changed()).await {
            Ok(Ok(())) => continue,
            _ => return Err(RpcError::Closed),
        }
    };
    let (replies, frames) = mpsc::channel(REPLY_FRAMES);
    let (whole, reader) = oneshot::channel();
    tx.try_send(Pending {
        request,
        replies,
        reader,
    })
    .map_err(|_| RpcError::Closed)?;
    Ok(Replies {
        frames,
        whole: Some(whole),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn message() -> InferenceRequest {
        InferenceRequest {
            id: "request".into(),
            token: "exportable-grant".into(),
            operation: "models".into(),
            headers: Default::default(),
            body: serde_json::Value::Null,
        }
    }
    #[tokio::test(start_paused = true)]
    async fn relay_is_scoped_bounded_and_does_not_replay_on_reconnect() {
        assert!(request("missing", message()).await.is_err());
        let (old, mut old_requests) = connect("relay-test");
        let mut response = request("relay-test", message()).await.unwrap();
        let pending = old_requests.recv().await.unwrap();
        pending
            .replies
            .send(InferenceReply {
                id: "request".into(),
                status: Some(200),
                data: b"catalog".to_vec(),
                done: true,
            })
            .await
            .unwrap();
        assert_eq!(response.recv().await.unwrap().data, b"catalog");
        let (new, mut requests) = connect("relay-test");
        drop(old);
        for _ in 0..4 {
            let _ = request("relay-test", message()).await.unwrap();
        }
        assert!(request("relay-test", message()).await.is_err());
        assert!(requests.try_recv().is_ok());
        drop(new);
        assert!(request("relay-test", message()).await.is_err());
        let (_new, mut requests) = connect("relay-test");
        assert!(requests.try_recv().is_err());
    }

    /// INF-4: the socket reader never waits on one consumer, so a consumer
    /// that is only slow must find every reply frame buffered when it reads.
    #[tokio::test(start_paused = true)]
    async fn a_slow_consumer_finds_every_reply_frame_buffered() {
        let (_socket, mut requests) = connect("slow-consumer");
        let mut replies = request("slow-consumer", message()).await.unwrap();
        let pending = requests.recv().await.unwrap();
        // A long reply arrives while the consumer reads nothing.
        for n in 0..REPLY_FRAMES {
            pending
                .replies
                .try_send(InferenceReply {
                    id: "request".into(),
                    status: None,
                    data: vec![0; 16 * 1024],
                    done: n + 1 == REPLY_FRAMES,
                })
                .expect("a reply frame was dropped for a slow consumer");
        }
        let mut received = 0;
        while let Some(reply) = replies.recv().await {
            received += 1;
            if reply.done {
                break;
            }
        }
        assert_eq!(received, REPLY_FRAMES);
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_waits_for_the_runtime_socket_to_attach() {
        let waiting = tokio::spawn(request("late-socket", message()));
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        let (_socket, mut requests) = connect("late-socket");
        let _replies = waiting.await.unwrap().unwrap();
        assert_eq!(requests.recv().await.unwrap().request.operation, "models");
    }
}
