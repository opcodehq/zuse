//! Computers from before `/api/relay/host`: each keeps a few connections
//! waiting per pairing. Remove once no supported Zuse registers this way.
use super::broker::RelayBroker;
use axum::{
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    sync::{Notify, oneshot},
    time::Instant,
};
use zuse_remote::{MAX_RECORD_BYTES, PairId};

const WAITING_PER_PAIR: usize = 8;

type Free = oneshot::Sender<oneshot::Sender<WebSocket>>;
#[derive(Default)]
struct Pair {
    waiting: VecDeque<(uuid::Uuid, Free)>,
    /// Waiting or in use: a computer replaces a connection once it is taken.
    connections: usize,
}
#[derive(Clone, Default)]
pub(super) struct Standby {
    pairs: Arc<Mutex<HashMap<String, Pair>>>,
    changed: Arc<Notify>,
}
struct Place {
    standby: Standby,
    pair: String,
    id: uuid::Uuid,
}
impl Drop for Place {
    fn drop(&mut self) {
        let mut pairs = self.standby.lock();
        if let Some(pair) = pairs.get_mut(&self.pair) {
            pair.waiting.retain(|(id, _)| *id != self.id);
            pair.connections -= 1;
            if pair.connections == 0 {
                pairs.remove(&self.pair);
            }
        }
        drop(pairs);
        self.standby.changed.notify_waiters();
    }
}
impl Standby {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Pair>> {
        self.pairs.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn has(&self, pair: &str) -> bool {
        self.lock().contains_key(pair)
    }
    /// A waiting connection of the computer, or `None` when it left.
    pub(super) async fn take(&self, pair: &str) -> Option<WebSocket> {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let free = self.lock().get_mut(pair)?.waiting.pop_front();
            let Some((_, free)) = free else {
                changed.await;
                continue;
            };
            let (give, taken) = oneshot::channel();
            if free.send(give).is_ok()
                && let Ok(socket) = taken.await
            {
                return Some(socket);
            }
        }
    }
}

pub(super) async fn register(
    State(broker): State<RelayBroker>,
    Path(pair): Path<String>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if broker.admitted(&headers).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if PairId::parse(&pair).is_err() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(permit) = broker.hosts.clone().try_acquire_owned() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    ws.max_message_size(MAX_RECORD_BYTES)
        .on_upgrade(move |socket| {
            broker.tasks.clone().track_future(async move {
                let _permit = permit;
                tokio::select! { biased;
                    _ = broker.shutdown.cancelled() => {}
                    _ = wait(broker.standby.clone(), pair, socket) => {}
                }
            })
        })
}
/// Keeps the connection open until a paired device needs it.
async fn wait(standby: Standby, name: String, mut socket: WebSocket) -> Option<()> {
    let id = uuid::Uuid::new_v4();
    let (free, mut wanted) = oneshot::channel();
    {
        let mut pairs = standby.lock();
        let pair = pairs.entry(name.clone()).or_default();
        if pair.waiting.len() >= WAITING_PER_PAIR {
            return None;
        }
        pair.waiting.push_back((id, free));
        pair.connections += 1;
    }
    let _place = Place {
        standby: standby.clone(),
        pair: name,
        id,
    };
    standby.changed.notify_waiters();
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            give = &mut wanted => {
                super::send(&mut socket, Message::Text("connected".into())).await?;
                give.ok()?.send(socket).ok()?;
                return Some(());
            }
            _ = ping.tick() => {
                if heard.elapsed() > Duration::from_secs(45) {
                    return None;
                }
                super::send(&mut socket, Message::Ping(Vec::new().into())).await?;
            }
            message = socket.next() => match message? {
                Ok(Message::Pong(_) | Message::Ping(_)) => heard = Instant::now(),
                _ => return None,
            }
        }
    }
}
