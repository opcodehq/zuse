//! Authenticated signaling supplies SDP/DTLS fingerprints. Preview bytes only
//! use the resulting reliable, ordered DataChannel; there is no edge byte relay.
use crate::mux::{Connector, Mux, PeerScoped, Stream, Transport};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;
use webrtc::{
    data_channel::{DataChannel, DataChannelEvent},
    peer_connection::{
        PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
        RTCIceGatheringState, RTCIceServer, RTCPeerConnectionState, RTCSessionDescription,
    },
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Signal {
    pub kind: String,
    pub session: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sdp: Option<RTCSessionDescription>,
}
#[derive(Clone)]
pub struct OutgoingSignal {
    pub to: String,
    pub signal: Signal,
}
struct Peer {
    session: String,
    pc: Arc<dyn PeerConnection>,
    ready: watch::Receiver<Option<Mux>>,
    gathered: watch::Receiver<bool>,
    stop: CancellationToken,
}
impl Peer {
    async fn close(&self) {
        self.stop.cancel();
        let _ = self.pc.close().await;
    }
}
struct Inner {
    device: String,
    connector: Arc<dyn Connector>,
    peers: Mutex<HashMap<String, Arc<Peer>>>,
    requested: Mutex<HashMap<String, tokio::time::Instant>>,
    output: mpsc::Sender<OutgoingSignal>,
    changed: Arc<Notify>,
    stop: CancellationToken,
    ice_servers: Vec<RTCIceServer>,
}
const PAIR_INTERVAL: Duration = Duration::from_secs(10);
#[derive(Clone)]
pub struct Peers(Arc<Inner>);
impl Peers {
    pub fn new(
        device: String,
        connector: Arc<dyn Connector>,
        stop: CancellationToken,
    ) -> (Self, mpsc::Receiver<OutgoingSignal>) {
        let (output, receiver) = mpsc::channel(64);
        (
            Self(Arc::new(Inner {
                device,
                connector,
                peers: Mutex::new(HashMap::new()),
                requested: Mutex::new(HashMap::new()),
                output,
                changed: Arc::new(Notify::new()),
                stop,
                ice_servers: vec![RTCIceServer {
                    urls: vec![
                        "stun:stun.l.google.com:19302".into(),
                        "stun:stun1.l.google.com:19302".into(),
                    ],
                    ..Default::default()
                }],
            })),
            receiver,
        )
    }
    /// Replace STUN servers; an empty list pairs over host candidates only.
    /// Must be called before the handle is shared.
    pub fn set_ice_servers(&mut self, urls: Vec<String>) -> anyhow::Result<()> {
        let inner = Arc::get_mut(&mut self.0).context("preview peers already shared")?;
        inner.ice_servers = if urls.is_empty() {
            Vec::new()
        } else {
            vec![RTCIceServer {
                urls,
                ..Default::default()
            }]
        };
        Ok(())
    }
    async fn send(&self, to: &str, signal: Signal) -> anyhow::Result<()> {
        tokio::select! { _ = self.0.stop.cancelled() => anyhow::bail!("preview networking stopped"), result = self.0.output.send(OutgoingSignal { to: to.into(), signal }) => { result?; Ok(()) } }
    }
    async fn create(
        &self,
        device: &str,
        session: String,
        initiator: bool,
    ) -> anyhow::Result<Arc<Peer>> {
        tracing::debug!(initiator, "creating preview peer");
        let (ready, receiver) = watch::channel(None);
        let (gathered, gathering) = watch::channel(false);
        let stop = self.0.stop.child_token();
        let handler = Arc::new(Handler {
            ready,
            gathered,
            channel_claimed: AtomicBool::new(false),
            // Streams this peer opens are attributed to its authenticated
            // device (sign-in callbacks only serve the device that asked).
            connector: Arc::new(PeerScoped::new(device, self.0.connector.clone())),
            initiator,
            stop: stop.clone(),
            changed: self.0.changed.clone(),
        });
        let pc: Arc<dyn PeerConnection> = Arc::new(
            PeerConnectionBuilder::new()
                .with_configuration(
                    RTCConfigurationBuilder::new()
                        .with_ice_servers(self.0.ice_servers.clone())
                        .build(),
                )
                .with_handler(handler.clone())
                .with_udp_addrs(vec!["0.0.0.0:0"])
                .with_data_channel_send_buffer_limit(256 * 1024)
                .with_sctp_receive_buffer_size(512 * 1024)
                .build()
                .await?,
        );
        if initiator {
            let channel = pc.create_data_channel("zuse-preview-v1", None).await?;
            handler.attach(channel);
        }
        tracing::debug!(initiator, "created preview peer");
        Ok(Arc::new(Peer {
            session,
            pc,
            ready: receiver,
            gathered: gathering,
            stop,
        }))
    }
    async fn description(&self, peer: &Peer, offer: bool) -> anyhow::Result<RTCSessionDescription> {
        tracing::debug!(offer, "creating preview description");
        let description = if offer {
            peer.pc.create_offer(None).await?
        } else {
            peer.pc.create_answer(None).await?
        };
        peer.pc.set_local_description(description).await?;
        tracing::debug!(offer, "gathering preview candidates");
        // Include candidates gathered so far. A STUN probe on an unreachable
        // interface/server may never report Complete; that must not discard
        // usable host or server-reflexive candidates from the other probes.
        let mut gathered = peer.gathered.clone();
        match tokio::time::timeout(Duration::from_secs(3), gathered.wait_for(|done| *done)).await {
            Ok(result) => {
                result.context("preview candidate gathering stopped")?;
            }
            Err(_) => {
                tracing::warn!("preview STUN discovery incomplete; trying available ICE candidates")
            }
        }
        let description = peer
            .pc
            .local_description()
            .await
            .context("missing local preview SDP")?;
        tracing::debug!(offer, "sending preview description");
        anyhow::ensure!(
            description.sdp.contains("a=candidate:"),
            "No local preview connection candidates are available"
        );
        Ok(description)
    }
    /// `requested` marks an offer made because the other device asked for one.
    async fn offer(&self, device: &str, session: String, requested: bool) -> anyhow::Result<()> {
        let mut peers = self.0.peers.lock().await;
        if let Some(existing) = peers.get(device) {
            // A live peer is reused, unless the other device asked to pair
            // under a new session: it has dropped its side, so ours is a
            // zombie whose failure would only surface once ICE consent
            // expires (~30s), stalling every request until then.
            if !existing.stop.is_cancelled() && (!requested || existing.session == session) {
                return Ok(());
            }
        }
        anyhow::ensure!(
            peers.len() < 16 || peers.contains_key(device),
            "too many preview peers"
        );
        let peer = self.create(device, session, true).await?;
        if let Some(old) = peers.insert(device.into(), peer.clone()) {
            old.close().await;
        }
        drop(peers);
        let result = async {
            let sdp = self.description(&peer, true).await?;
            self.send(
                device,
                Signal {
                    kind: "offer".into(),
                    session: peer.session.clone(),
                    sdp: Some(sdp),
                },
            )
            .await
        }
        .await;
        if result.is_err() {
            peer.close().await;
        }
        result
    }
    /// Called only for messages stamped by the authenticated coordinator.
    pub async fn signal(&self, device: &str, signal: Signal) -> anyhow::Result<()> {
        anyhow::ensure!(
            device != self.0.device && !signal.session.is_empty() && signal.session.len() <= 128,
            "invalid preview pairing"
        );
        match signal.kind.as_str() {
            "connect" => {
                anyhow::ensure!(
                    self.0.device.as_str() < device && signal.sdp.is_none(),
                    "invalid preview initiator"
                );
                self.offer(device, signal.session, true).await?;
            }
            "offer" => {
                anyhow::ensure!(
                    device < self.0.device.as_str(),
                    "invalid preview offer sender"
                );
                let mut peers = self.0.peers.lock().await;
                anyhow::ensure!(
                    peers.len() < 16 || peers.contains_key(device),
                    "too many preview peers"
                );
                let peer = self.create(device, signal.session, false).await?;
                if let Some(old) = peers.insert(device.into(), peer.clone()) {
                    old.close().await;
                }
                drop(peers);
                let result = async {
                    peer.pc
                        .set_remote_description(signal.sdp.context("missing offer")?)
                        .await?;
                    let sdp = self.description(&peer, false).await?;
                    self.send(
                        device,
                        Signal {
                            kind: "answer".into(),
                            session: peer.session.clone(),
                            sdp: Some(sdp),
                        },
                    )
                    .await
                }
                .await;
                if result.is_err() {
                    peer.close().await;
                }
                result?;
            }
            "answer" => {
                anyhow::ensure!(
                    self.0.device.as_str() < device,
                    "invalid preview answer sender"
                );
                let peer = self
                    .0
                    .peers
                    .lock()
                    .await
                    .get(device)
                    .cloned()
                    .context("unexpected preview answer")?;
                anyhow::ensure!(peer.session == signal.session, "stale preview answer");
                peer.pc
                    .set_remote_description(signal.sdp.context("missing answer")?)
                    .await?;
            }
            _ => anyhow::bail!("unknown preview signaling message"),
        }
        self.0.changed.notify_waiters();
        Ok(())
    }
    pub async fn open(
        &self,
        device: &str,
        service: &str,
        websocket: bool,
    ) -> anyhow::Result<Stream> {
        let device = device.to_owned();
        let result = tokio::time::timeout(Duration::from_secs(30), async {
            // A failed or transport-dead peer is closed here; the loop below
            // pairs afresh.
            let stale = self.0.peers.lock().await.get(&device).cloned().filter(|p| {
                p.stop.is_cancelled() || p.ready.borrow().as_ref().is_some_and(Mux::is_closed)
            });
            if let Some(peer) = stale { peer.close().await; }
            loop {
                let changed = self.0.changed.notified();
                let mux = self.0.peers.lock().await.get(&device).and_then(|peer| peer.ready.borrow().clone());
                if let Some(mux) = mux.filter(|m| !m.is_closed()) { return mux.open(service, websocket).await; }
                // Pairing is re-attempted while waiting, so one lost signal or
                // a stalled attempt costs at most the pacing interval rather
                // than the whole timeout.
                self.pair(&device).await?;
                tokio::select! { _ = self.0.stop.cancelled() => anyhow::bail!("preview networking stopped"), _ = changed => {}, _ = tokio::time::sleep(Duration::from_millis(100)) => {} }
            }
        }).await;
        if result.is_err() {
            self.remove(&device).await;
        }
        result.context("Could not connect directly to this device. Check that both devices are online and their networks allow WebRTC.")?
    }
    /// Starts (or asks the initiating device to start) a pairing attempt, at
    /// most once per pacing interval per device. `remove` resets the pacing.
    async fn pair(&self, device: &str) -> anyhow::Result<()> {
        {
            let mut requested = self.0.requested.lock().await;
            let now = tokio::time::Instant::now();
            if requested
                .get(device)
                .is_some_and(|at| now.duration_since(*at) < PAIR_INTERVAL)
            {
                return Ok(());
            }
            requested.insert(device.to_owned(), now);
        }
        let session = uuid::Uuid::new_v4().to_string();
        if self.0.device.as_str() < device {
            self.offer(device, session, false).await
        } else {
            self.send(
                device,
                Signal {
                    kind: "connect".into(),
                    session,
                    sdp: None,
                },
            )
            .await
        }
    }
    pub async fn remove(&self, device: &str) {
        self.0.requested.lock().await.remove(device);
        if let Some(peer) = self.0.peers.lock().await.remove(device) {
            peer.close().await;
        }
        self.0.changed.notify_waiters();
    }
    pub async fn clear(&self) {
        self.0.requested.lock().await.clear();
        let peers = std::mem::take(&mut *self.0.peers.lock().await);
        for (_, peer) in peers {
            peer.close().await;
        }
        self.0.changed.notify_waiters();
    }
}
struct Handler {
    channel_claimed: AtomicBool,
    ready: watch::Sender<Option<Mux>>,
    gathered: watch::Sender<bool>,
    connector: Arc<dyn Connector>,
    initiator: bool,
    stop: CancellationToken,
    changed: Arc<Notify>,
}
impl Handler {
    fn attach(&self, channel: Arc<dyn DataChannel>) {
        if self.channel_claimed.swap(true, Ordering::SeqCst) {
            tokio::spawn(async move {
                let _ = channel.close().await;
            });
            return;
        }
        let ready = self.ready.clone();
        let connector = self.connector.clone();
        let stop = self.stop.clone();
        let initiator = self.initiator;
        let changed = self.changed.clone();
        tokio::spawn(async move {
            let valid = channel.label().await.is_ok_and(|s| s == "zuse-preview-v1")
                && channel.ordered().await.unwrap_or(false)
                && channel.max_retransmits().await.is_ok_and(|v| v.is_none())
                && channel
                    .max_packet_life_time()
                    .await
                    .is_ok_and(|v| v.is_none());
            if !valid {
                let _ = channel.close().await;
                return;
            }
            loop {
                let event = tokio::select! { _ = stop.cancelled() => return, event = channel.poll() => event };
                match event {
                    Some(DataChannelEvent::OnOpen) => {
                        if ready.borrow().is_some() {
                            let _ = channel.close().await;
                            return;
                        }
                        let mux = Mux::start(
                            Arc::new(ChannelTransport(channel)),
                            connector,
                            initiator,
                            stop.child_token(),
                        );
                        ready.send_replace(Some(mux));
                        changed.notify_waiters();
                        return;
                    }
                    None | Some(DataChannelEvent::OnClose) => return,
                    _ => {}
                }
            }
        });
    }
}
#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            self.gathered.send_replace(true);
        }
    }
    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        if matches!(
            state,
            RTCPeerConnectionState::Failed
                | RTCPeerConnectionState::Closed
                | RTCPeerConnectionState::Disconnected
        ) {
            self.stop.cancel();
            self.ready.send_replace(None);
            self.changed.notify_waiters();
        }
    }
    async fn on_data_channel(&self, channel: Arc<dyn DataChannel>) {
        self.attach(channel);
    }
}
struct ChannelTransport(Arc<dyn DataChannel>);
#[async_trait::async_trait]
impl Transport for ChannelTransport {
    async fn send(&self, bytes: &[u8]) -> anyhow::Result<()> {
        self.0.send(bytes::BytesMut::from(bytes)).await?;
        Ok(())
    }
    async fn receive(&self) -> anyhow::Result<Vec<u8>> {
        loop {
            match self.0.poll().await {
                Some(DataChannelEvent::OnMessage(message)) => {
                    anyhow::ensure!(
                        message.data.len() <= 8197,
                        "oversized preview DataChannel frame"
                    );
                    return Ok(message.data.to_vec());
                }
                None | Some(DataChannelEvent::OnClose) => {
                    anyhow::bail!("preview DataChannel closed")
                }
                _ => {}
            }
        }
    }
}
