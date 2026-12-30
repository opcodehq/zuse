//! Who is connected to each shared chat, and the frames they still need.
//!
//! A room keeps the last snapshot and the changes since. Each viewer holds
//! only its place in that log and takes what it is missing when it is ready,
//! so a slow viewer costs no memory and never slows another.
use super::Saved;
use axum::body::Bytes;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::Instant,
};
use uuid::Uuid;
use zuse_protocol::shared_chats::{Header, Kind, ToHost, ToViewer};

/// How long a room stays warm after its last viewer leaves, so a reload or a
/// dropped connection doesn't cost another snapshot.
const LINGER: Duration = Duration::from_secs(60);
/// Every frame in this process: arriving, kept, on its way to storage or still
/// being read by a slow viewer. The API runs in 384 MB.
const MEMORY: usize = 64 * 1024 * 1024;
const VIEWERS_PER_SHARE: usize = 50;
/// What one link may move in a day before it is refused until tomorrow.
const SHARE_DAILY_BYTES: u64 = 5_000_000_000;
/// What all links together may move in a day before the log says so.
const DAILY_ALERT_BYTES: u64 = 5_000_000_000;
/// A computer isn't asked for a whole snapshot more often than this.
const REFRESH_GAP: Duration = Duration::from_secs(10);
/// How long a stopped link is remembered, for whoever was just let in.
const ENDED: Duration = Duration::from_secs(120);
/// Connections one account's computers can have, and what they can hold of
/// the memory above, so nobody can fill it for everyone.
const HOSTS_PER_ACCOUNT: usize = 8;
const MEMORY_PER_ACCOUNT: usize = 16 * 1024 * 1024;
/// Changes may outgrow the snapshot by this much before a new one is asked for.
const LOG_FLOOR: usize = 512 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A frame and its place in the memory limit, until nobody needs it.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) bytes: Bytes,
    _memory: Vec<OwnedSemaphorePermit>,
}
impl Held {
    pub(crate) fn new(bytes: Bytes, memory: Vec<OwnedSemaphorePermit>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            _memory: memory,
        })
    }
}

pub(crate) struct Hub {
    rooms: Mutex<HashMap<Uuid, Arc<Room>>>,
    pub(crate) memory: Arc<Semaphore>,
    served: Mutex<Served>,
    /// Links that were just stopped, or changed who may watch and for how long.
    ended: Mutex<HashMap<Uuid, Instant>>,
    revised: Mutex<HashMap<Uuid, Instant>>,
    hosts: Mutex<HashMap<String, usize>>,
    /// What each account may still hold, for as long as it holds anything.
    budgets: Mutex<HashMap<String, Weak<Semaphore>>>,
    /// Links with a copy on its way to storage.
    saving: Mutex<HashSet<Uuid>>,
}
impl Default for Hub {
    fn default() -> Self {
        Self::with_memory(MEMORY)
    }
}

#[derive(Default)]
struct Served {
    day: i64,
    total: u64,
    shares: HashMap<Uuid, u64>,
}

/// The copy in memory, by its storage key.
pub(crate) type KeptCopy = tokio::sync::Mutex<Option<(String, Arc<Held>)>>;
struct Room {
    share: Uuid,
    state: Mutex<State>,
    changed: watch::Sender<()>,
    /// The kept copy, for as long as the room is warm: many people opening an
    /// offline chat read it from storage once.
    copy: KeptCopy,
}
impl Room {
    fn drop_copy(&self) {
        // Whoever is reading it now doesn't keep it if it isn't needed.
        if let Ok(mut copy) = self.copy.try_lock() {
            *copy = None;
        }
    }
}
#[derive(Default)]
struct State {
    host: Option<Host>,
    /// What the people watching are called, in the order they came.
    viewers: BTreeMap<u64, String>,
    joined: u64,
    /// The computer is asked to send changes as they happen.
    live: bool,
    /// Counts departures, so an old linger timer does nothing.
    left: u64,
    log: Option<Log>,
    saved: Option<Saved>,
    /// When a snapshot was last asked for, and whether one is about to be.
    asked: Option<Instant>,
    asking: bool,
    /// The link has had its share of the day.
    spent: bool,
    ended: bool,
    /// Whoever was let in before this has to be let in again.
    revised: Option<Instant>,
}
struct Host {
    connection: u64,
    tx: mpsc::UnboundedSender<ToHost>,
}
struct Log {
    /// The computer has been here since it sent the snapshot. If not, this is
    /// only what the chat was then.
    current: bool,
    stream: [u8; 8],
    /// The snapshot's place; the changes follow it one by one.
    first: u64,
    snapshot: Arc<Held>,
    deltas: Vec<Arc<Held>>,
    delta_bytes: usize,
    refreshing: bool,
    /// Until when it was current.
    at: i64,
}
impl Log {
    fn leave(&mut self) {
        if std::mem::replace(&mut self.current, false) {
            self.at = super::now();
        }
    }
    fn last(&self) -> u64 {
        self.first.saturating_add(self.deltas.len() as u64)
    }
}

/// The last frame a viewer has.
pub(crate) type Place = ([u8; 8], u64);

/// What a viewer should do next.
#[derive(Debug, Default)]
pub(crate) struct Next {
    pub frames: Vec<Arc<Held>>,
    pub place: Option<Place>,
    pub online: bool,
    /// When the chat was as the log says, if there is one.
    pub log: Option<i64>,
    /// It is like that now.
    pub current: bool,
    pub saved: Option<Saved>,
}

impl Hub {
    pub(crate) fn with_memory(bytes: usize) -> Self {
        Self {
            rooms: Mutex::default(),
            memory: Arc::new(Semaphore::new(bytes)),
            served: Mutex::default(),
            ended: Mutex::default(),
            revised: Mutex::default(),
            hosts: Mutex::default(),
            budgets: Mutex::default(),
            saving: Mutex::default(),
        }
    }

    /// A place for one of the account's computers, until it is dropped.
    pub(crate) fn host(self: &Arc<Self>, account: &str) -> Option<HostPlace> {
        let mut hosts = lock(&self.hosts);
        let count = hosts.entry(account.to_owned()).or_default();
        if *count >= HOSTS_PER_ACCOUNT {
            return None;
        }
        *count += 1;
        Some(HostPlace {
            memory: self.memory_for(account),
            hub: self.clone(),
            account: account.to_owned(),
        })
    }
    /// What an account's frames count toward: its own memory, then everyone's,
    /// so waiting for its own takes nothing from others.
    /// Its own lasts while any frame or connection of it does, so connecting
    /// again doesn't make it larger.
    pub(crate) fn memory_for(&self, account: &str) -> [Arc<Semaphore>; 2] {
        let mut budgets = lock(&self.budgets);
        let budget = budgets.get(account).and_then(Weak::upgrade);
        let budget = budget.unwrap_or_else(|| {
            budgets.retain(|_, budget| budget.strong_count() > 0);
            let budget = Arc::new(Semaphore::new(MEMORY_PER_ACCOUNT));
            budgets.insert(account.to_owned(), Arc::downgrade(&budget));
            budget
        });
        [budget, self.memory.clone()]
    }
    /// Lets one copy of a link go to storage, from the connection that sends
    /// it now. None can start once the link has ended, so whoever ends it only
    /// has to wait for the one that did.
    pub(crate) fn begin_save(self: &Arc<Self>, share: Uuid, connection: u64) -> Option<Saving> {
        let mut saving = lock(&self.saving);
        let current = self
            .room(share)
            .is_some_and(|room| lock(&room.state).sent_by(connection));
        (current && !self.was_ended(share) && saving.insert(share)).then(|| Saving {
            hub: self.clone(),
            share,
            connection,
        })
    }
    pub(crate) fn is_saving(&self, share: Uuid) -> bool {
        lock(&self.saving).contains(&share)
    }
    fn was_ended(&self, share: Uuid) -> bool {
        lock(&self.ended)
            .get(&share)
            .is_some_and(|at| at.elapsed() < ENDED)
    }

    /// The room, with `enter` applied before anyone can remove it.
    /// A link that ended just before says so: nobody can come in after `end`
    /// has emptied it.
    fn enter<T>(&self, share: Uuid, enter: impl FnOnce(&mut State) -> T) -> (Arc<Room>, T) {
        let mut rooms = lock(&self.rooms);
        let ended = self.was_ended(share);
        let revised = lock(&self.revised).get(&share).copied();
        let room = rooms
            .entry(share)
            .or_insert_with(|| {
                Arc::new(Room {
                    share,
                    state: Mutex::default(),
                    changed: watch::channel(()).0,
                    copy: Default::default(),
                })
            })
            .clone();
        let mut state = lock(&room.state);
        state.ended |= ended;
        state.revised = state.revised.max(revised);
        let result = enter(&mut state);
        drop(state);
        (room, result)
    }
    fn room(&self, share: Uuid) -> Option<Arc<Room>> {
        lock(&self.rooms).get(&share).cloned()
    }
    fn forget_empty(&self, room: &Arc<Room>) {
        let mut rooms = lock(&self.rooms);
        let state = lock(&room.state);
        if state.host.is_none()
            && state.viewers.is_empty()
            && rooms
                .get(&room.share)
                .is_some_and(|current| Arc::ptr_eq(current, room))
        {
            rooms.remove(&room.share);
        }
    }

    /// A computer starts sending this share. The newest connection wins: an
    /// older one is usually the same computer before its network changed.
    pub(crate) fn open(&self, share: Uuid, connection: u64, tx: mpsc::UnboundedSender<ToHost>) {
        let (room, ()) = self.enter(share, |state| {
            if state.ended {
                let _ = tx.send(ToHost::Ended { share });
                return;
            }
            // A slow answer let the older one in last.
            if state
                .host
                .as_ref()
                .is_some_and(|host| host.connection > connection)
            {
                return;
            }
            // The one it replaces may not have closed.
            if let Some(log) = &mut state.log {
                log.leave();
            }
            state.host = Some(Host { connection, tx });
            state.tell_viewers(share);
        });
        self.forget_empty(&room);
        room.changed.send_replace(());
    }
    pub(crate) fn close(&self, share: Uuid, connection: u64) {
        let Some(room) = self.room(share) else { return };
        {
            let mut state = lock(&room.state);
            if !state.sent_by(connection) {
                return;
            }
            state.host = None;
            if let Some(log) = &mut state.log {
                log.leave();
            }
        }
        room.changed.send_replace(());
        self.forget_empty(&room);
    }

    /// Takes a frame from the computer. One from a connection that has been
    /// replaced, or that arrives after everyone has left, is dropped.
    pub(crate) fn accept(self: &Arc<Self>, share: Uuid, connection: u64, frame: Arc<Held>) {
        let (Some(room), Some(header)) = (self.room(share), Header::decode(&frame.bytes)) else {
            return;
        };
        let refresh = {
            let mut state = lock(&room.state);
            if !state.sent_by(connection) || !state.live {
                return;
            }
            state.take(header, frame)
        };
        if refresh {
            self.ask_refresh(&room);
        }
        // The kept copy gives its memory to what the computer sends now.
        room.drop_copy();
        room.changed.send_replace(());
    }
    /// A frame there was no memory for. The rest of the log is no use without
    /// it, and a new snapshot is asked for once some may be free again.
    pub(crate) fn missed(self: &Arc<Self>, share: Uuid, connection: u64) {
        let Some(room) = self.room(share) else { return };
        {
            let mut state = lock(&room.state);
            if !state.sent_by(connection) || !state.live {
                return;
            }
            state.log = None;
            state.asked = Some(Instant::now());
        }
        // It may take the room the next one needs.
        room.drop_copy();
        room.changed.send_replace(());
        tracing::warn!(
            code = "shared_chat_memory_full",
            "A shared chat frame was dropped"
        );
        self.ask_refresh(&room);
    }
    fn ask_refresh(self: &Arc<Self>, room: &Arc<Room>) {
        let wait = {
            let mut state = lock(&room.state);
            if state.asking {
                return;
            }
            let wait = state.asked.map_or(Duration::ZERO, |at| {
                REFRESH_GAP.saturating_sub(at.elapsed())
            });
            if wait.is_zero() {
                return state.refresh(room.share);
            }
            state.asking = true;
            wait
        };
        let room = room.clone();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let mut state = lock(&room.state);
            state.asking = false;
            state.refresh(room.share);
        });
    }

    pub(crate) fn saved(&self, share: Uuid, saved: Saved, place: Place) {
        if let Some(room) = self.room(share) {
            {
                let mut state = lock(&room.state);
                state.saved = Some(saved);
                // It may be newer than what an earlier connection sent.
                state
                    .log
                    .take_if(|log| !log.current && (log.stream, log.last()) < place);
            }
            room.drop_copy();
            room.changed.send_replace(());
        }
    }

    /// The link was stopped: everyone is disconnected, and whoever was just
    /// let in is turned away.
    pub(crate) fn end(&self, share: Uuid) {
        {
            let mut ended = lock(&self.ended);
            ended.retain(|_, at| at.elapsed() < ENDED);
            ended.insert(share, Instant::now());
        }
        let Some(room) = lock(&self.rooms).remove(&share) else {
            return;
        };
        {
            let mut state = lock(&room.state);
            state.ended = true;
            state.log = None;
            if let Some(host) = state.host.take() {
                let _ = host.tx.send(ToHost::Ended { share });
            }
        }
        room.drop_copy();
        room.changed.send_replace(());
    }
    /// Who may watch, or for how long, has changed: everyone comes back and is
    /// let in again, or not.
    pub(crate) fn revise(&self, share: Uuid) {
        let now = Instant::now();
        {
            let mut revised = lock(&self.revised);
            revised.retain(|_, at| at.elapsed() < ENDED);
            revised.insert(share, now);
        }
        if let Some(room) = self.room(share) {
            lock(&room.state).revised = Some(now);
            room.changed.send_replace(());
        }
    }
    /// The link has had its share of the day: viewers are told, and the
    /// computer stops sending.
    pub(crate) fn spend(&self, share: Uuid) {
        let Some(room) = self.room(share) else { return };
        {
            let mut state = lock(&room.state);
            if state.spent {
                return;
            }
            state.spent = true;
            state.live = false;
            state.log = None;
            state.tell_viewers(share);
        }
        room.drop_copy();
        room.changed.send_replace(());
    }

    /// `None` when the link is full or was watched too much today.
    pub(crate) fn watch(
        self: &Arc<Self>,
        share: Uuid,
        saved: Option<Saved>,
        pass: Pass,
    ) -> Option<Viewer> {
        let (room, joined) = self.enter(share, |state| {
            let spent = self.moved(share) >= SHARE_DAILY_BYTES;
            if spent || state.viewers.len() >= VIEWERS_PER_SHARE {
                return None;
            }
            state.joined += 1;
            state.viewers.insert(state.joined, pass.name);
            state.live = true;
            state.spent = false;
            state.found(saved);
            state.tell_viewers(share);
            Some(state.joined)
        });
        let Some(id) = joined else {
            self.forget_empty(&room);
            return None;
        };
        Some(Viewer {
            changed: room.changed.subscribe(),
            hub: self.clone(),
            room,
            id,
            admitted: pass.admitted,
            until: pass.until,
        })
    }

    fn leave(self: &Arc<Self>, room: &Arc<Room>, viewer: u64) {
        let left = {
            let mut state = lock(&room.state);
            state.viewers.remove(&viewer);
            if state.ended {
                drop(state);
                return self.forget_empty(room);
            }
            state.left += 1;
            state.tell_viewers(room.share);
            state.viewers.is_empty().then_some(state.left)
        };
        let Some(left) = left else { return };
        // Not the room itself: a stopped link gives its memory back at once.
        let (hub, room) = (self.clone(), Arc::downgrade(room));
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            tokio::time::sleep(LINGER).await;
            let Some(room) = room.upgrade() else { return };
            {
                let mut state = lock(&room.state);
                if !state.viewers.is_empty() || state.left != left {
                    return;
                }
                state.live = false;
                state.log = None;
                state.tell_viewers(room.share);
            }
            *room.copy.lock().await = None;
            hub.forget_empty(&room);
        });
    }

    fn moved(&self, share: Uuid) -> u64 {
        let served = lock(&self.served);
        if served.day != today() {
            return 0;
        }
        served.shares.get(&share).copied().unwrap_or(0)
    }
    /// Counts bytes that went through for a share. `false` once it has had
    /// its share of the day, which ends it for today.
    pub(crate) fn count(&self, share: Uuid, bytes: usize) -> bool {
        let within = self.count_on(today(), share, bytes);
        if !within {
            self.spend(share);
        }
        within
    }
    fn count_on(&self, day: i64, share: Uuid, bytes: usize) -> bool {
        let mut served = lock(&self.served);
        if served.day != day {
            *served = Served {
                day,
                ..Default::default()
            };
        }
        let before = served.total;
        served.total += bytes as u64;
        if before < DAILY_ALERT_BYTES && served.total >= DAILY_ALERT_BYTES {
            tracing::warn!(
                code = "shared_chat_traffic_high",
                bytes = served.total,
                shares = served.shares.len(),
                "Shared chats moved more than usual today"
            );
        }
        let moved = served.shares.entry(share).or_default();
        *moved += bytes as u64;
        *moved < SHARE_DAILY_BYTES
    }
    #[cfg(test)]
    pub(crate) fn forget(&self, share: Uuid) {
        lock(&self.rooms).remove(&share);
    }
    #[cfg(test)]
    pub(crate) fn rooms(&self) -> usize {
        lock(&self.rooms).len()
    }
}
fn today() -> i64 {
    super::now() / 86_400_000
}

impl State {
    /// A kept copy the database named, unless a later one is known.
    fn found(&mut self, saved: Option<Saved>) {
        if saved.as_ref().map(|s| s.at) > self.saved.as_ref().map(|s| s.at) {
            self.saved = saved;
        }
    }
    fn tell_viewers(&self, share: Uuid) {
        if let Some(host) = &self.host {
            let _ = host.tx.send(ToHost::Viewers {
                share,
                names: self.viewers.values().cloned().collect(),
                live: self.live,
            });
        }
    }
    fn sent_by(&self, connection: u64) -> bool {
        self.host.as_ref().map(|host| host.connection) == Some(connection)
    }
    /// Whether a new snapshot is needed.
    fn take(&mut self, header: Header, frame: Arc<Held>) -> bool {
        match (header.kind, &mut self.log) {
            (Kind::Snapshot, log) => {
                *log = Some(Log {
                    current: true,
                    stream: header.stream,
                    first: header.seq,
                    snapshot: frame,
                    deltas: Vec::new(),
                    delta_bytes: 0,
                    refreshing: false,
                    at: super::now(),
                });
                false
            }
            (Kind::Delta, Some(log))
                if log.stream == header.stream && log.last().checked_add(1) == Some(header.seq) =>
            {
                log.delta_bytes += frame.bytes.len();
                log.deltas.push(frame);
                let outgrown = log.delta_bytes > log.snapshot.bytes.len().max(LOG_FLOOR);
                outgrown && !std::mem::replace(&mut log.refreshing, outgrown)
            }
            // A change with nothing to apply it to.
            (Kind::Delta, _) => {
                self.log = None;
                true
            }
        }
    }
    fn refresh(&mut self, share: Uuid) {
        if let Some(host) = self.host.as_ref().filter(|_| self.live) {
            let _ = host.tx.send(ToHost::Refresh { share });
            self.asked = Some(Instant::now());
        }
    }
    fn next(&self, place: Option<Place>) -> Next {
        let mut next = Next {
            online: self.host.is_some(),
            log: self.log.as_ref().map(|log| log.at),
            current: self.log.as_ref().is_some_and(|log| log.current),
            saved: self.saved.clone(),
            place,
            ..Default::default()
        };
        let Some(log) = &self.log else { return next };
        next.place = Some((log.stream, log.last()));
        next.frames = match place {
            // A new snapshot that says what the viewer already has isn't sent.
            Some((stream, seq))
                if stream == log.stream && (log.first..=log.last()).contains(&seq) =>
            {
                log.deltas[(seq - log.first) as usize..].to_vec()
            }
            _ => std::iter::once(log.snapshot.clone())
                .chain(log.deltas.iter().cloned())
                .collect(),
        };
        next
    }
}

/// What someone was let in with.
pub(crate) struct Pass {
    pub name: String,
    /// When they were checked, before the database was asked.
    pub admitted: Instant,
    /// When the link runs out.
    pub until: Instant,
}
/// Why nothing more is sent to a viewer.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// For good: this says why.
    Said(ToViewer),
    /// Until they have been let in again.
    Again,
}

/// One person with the link open. Dropping it leaves the room.
pub(crate) struct Viewer {
    hub: Arc<Hub>,
    room: Arc<Room>,
    changed: watch::Receiver<()>,
    id: u64,
    admitted: Instant,
    until: Instant,
}
impl Viewer {
    pub(crate) fn next(&mut self, place: Option<Place>) -> Next {
        self.changed.borrow_and_update();
        lock(&self.room.state).next(place)
    }
    pub(crate) fn copy(&self) -> &KeptCopy {
        &self.room.copy
    }
    pub(crate) fn memory_for(&self, account: &str) -> [Arc<Semaphore>; 2] {
        self.hub.memory_for(account)
    }
    pub(crate) fn count(&self, bytes: usize) {
        self.hub.count(self.room.share, bytes);
    }
    pub(crate) fn found(&self, saved: Option<Saved>) {
        lock(&self.room.state).found(saved);
    }
    /// This is still the newest kept copy, and nothing better has come.
    pub(crate) fn wants(&self, copy: &Saved) -> bool {
        let state = lock(&self.room.state);
        state.log.is_none() && !state.ended && !state.spent && state.saved.as_ref() == Some(copy)
    }
    pub(crate) async fn unwanted(&self, copy: &Saved) {
        let mut changed = self.changed.clone();
        while self.wants(copy) {
            let _ = changed.changed().await;
        }
    }
    /// Why nothing more is sent, once that is so.
    pub(crate) fn over(&self) -> Option<Over> {
        let state = lock(&self.room.state);
        if state.ended {
            Some(Over::Said(ToViewer::Ended))
        } else if state.revised.is_some_and(|at| at >= self.admitted) {
            Some(Over::Again)
        } else if Instant::now() >= self.until {
            Some(Over::Said(ToViewer::Expired))
        } else if state.spent {
            Some(Over::Said(ToViewer::Busy))
        } else {
            None
        }
    }
    /// Something changed, or the link ran out.
    pub(crate) async fn changed(&mut self) {
        // The room outlives its viewers, so the sender is never gone.
        tokio::select! {
            _ = self.changed.changed() => {}
            () = tokio::time::sleep_until(self.until) => {}
        }
    }
}
impl Drop for Viewer {
    fn drop(&mut self) {
        self.hub.leave(&self.room, self.id);
    }
}

pub(crate) struct HostPlace {
    hub: Arc<Hub>,
    account: String,
    /// What its frames count toward ([`Hub::memory_for`]).
    pub(crate) memory: [Arc<Semaphore>; 2],
}
impl Drop for HostPlace {
    fn drop(&mut self) {
        let mut hosts = lock(&self.hub.hosts);
        if let Some(count) = hosts.get_mut(&self.account) {
            *count -= 1;
            if *count == 0 {
                hosts.remove(&self.account);
            }
        }
    }
}
/// A copy on its way to storage.
pub(crate) struct Saving {
    hub: Arc<Hub>,
    pub(crate) share: Uuid,
    connection: u64,
}
impl Saving {
    /// The computer has reconnected since, and may have kept a newer copy.
    pub(crate) fn is_outdated(&self) -> bool {
        self.hub.room(self.share).is_some_and(|room| {
            lock(&room.state)
                .host
                .as_ref()
                .is_some_and(|host| host.connection != self.connection)
        })
    }
}
impl Drop for Saving {
    fn drop(&mut self) {
        lock(&self.hub.saving).remove(&self.share);
    }
}
