//! This computer's one connection to the relay, and a sender per shared chat.
use super::{
    Inner, lock,
    sender::{Change, Sender},
    store::Link,
};
use anyhow::{Context, Result};
use futures::{SinkExt, StreamExt};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};
use uuid::Uuid;
use zuse_model::parts::MessageStatus;
use zuse_protocol::shared_chats::{FromHost, Op, ToHost, envelope, pieces};

/// How often people watching get what changed.
const TICK: Duration = Duration::from_millis(250);
/// A finished reply is kept once nothing has changed for this long.
const SETTLED: Duration = Duration::from_secs(5);
/// A turn that keeps going is kept this often anyway.
const LONG_TURN: Duration = Duration::from_secs(10 * 60);
/// A copy that couldn't be kept is tried again after this, then less and less.
const RETRY: Duration = Duration::from_secs(60);
const RETRY_LIMIT: Duration = Duration::from_secs(6 * 3600);
/// A chat that couldn't be sent is tried again after this.
const REST: Duration = Duration::from_secs(60);
/// The relay pings every 25 seconds.
const SILENCE: Duration = Duration::from_secs(75);

/// What the relay tells one chat's sender.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    Live(bool),
    Refresh,
    Saved(bool),
}
struct Sending {
    events: mpsc::UnboundedSender<Event>,
    task: JoinHandle<()>,
}
impl Drop for Sending {
    fn drop(&mut self) {
        self.task.abort();
    }
}
/// A sealed frame for the relay, or the news that a sender gave up.
type Outgoing = (Uuid, Option<(Op, Vec<u8>)>);

/// Stays connected for as long as there is something to share.
pub(super) async fn run(inner: Arc<Inner>) {
    let mut changed = inner.changed.subscribe();
    let mut wait = Duration::from_secs(1);
    loop {
        changed.borrow_and_update();
        let account = inner.account();
        if inner.links_to_send(account.as_deref()).is_empty() {
            if changed.changed().await.is_err() {
                return;
            }
            continue;
        }
        let started = Instant::now();
        if let Err(error) = session(&inner, account).await {
            tracing::debug!(%error, "The shared chat connection ended");
        }
        lock(&inner.viewers).clear();
        if started.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_secs(1);
        }
        // A new link or sign-in doesn't wait out the delay.
        tokio::select! {
            _ = changed.changed() => {}
            _ = tokio::time::sleep(wait) => {}
        }
        wait = (wait * 2).min(Duration::from_secs(60));
    }
}

/// Marks the links nobody can use anymore. Beside [`finish_stops`], which can wait
/// for the server.
pub(super) async fn stop_unusable_links(inner: Arc<Inner>) {
    let mut changed = inner.changed.subscribe();
    let mut chats = inner.workspace.watch_chats();
    loop {
        changed.borrow_and_update();
        chats.borrow_and_update();
        inner.stop_unusable_links();
        let result = tokio::select! {
            result = changed.changed() => result,
            result = chats.changed() => result,
            // One may have run out long ago by now.
            () = tokio::time::sleep(RETRY_LIMIT) => Ok(()),
        };
        if result.is_err() {
            return;
        }
    }
}

/// Stops the marked links until the server confirms. Works without the
/// connection to the relay.
pub(super) async fn finish_stops(inner: Arc<Inner>) {
    let mut changed = inner.changed.subscribe();
    loop {
        changed.borrow_and_update();
        let retry = if inner.finish_stops().await {
            RETRY
        } else {
            RETRY_LIMIT
        };
        tokio::select! {
            result = changed.changed() => if result.is_err() {
                return;
            },
            _ = tokio::time::sleep(retry) => {}
        }
    }
}

async fn session(inner: &Arc<Inner>, account: Option<String>) -> Result<()> {
    // The connection is this account's: another's links would be refused on it.
    let request = inner
        .server()?
        .connect(account.as_deref().unwrap_or_default())
        .await?;
    let limits = WebSocketConfig {
        max_message_size: Some(64 * 1024),
        max_frame_size: Some(64 * 1024),
        ..Default::default()
    };
    let (socket, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_with_config(request, Some(limits), false),
    )
    .await
    .context("The relay didn't answer")??;
    let (mut sink, mut stream) = socket.split();
    // A few frames at most wait here; a slow connection slows the senders.
    let (out, mut frames) = mpsc::channel::<Outgoing>(4);
    // `None` for a chat that couldn't be sent, until it has rested.
    let mut sending: HashMap<Uuid, Option<Sending>> = HashMap::new();
    let mut changed = inner.changed.subscribe();
    let mut heard = tokio::time::Instant::now();
    let mut rested = heard;
    loop {
        changed.borrow_and_update();
        if inner.account() != account {
            sink.close().await?;
            return Ok(());
        }
        let links = inner.links_to_send(account.as_deref());
        let runs_out = links.iter().map(|link| link.expires_at).min();
        let ended: Vec<Uuid> = sending
            .keys()
            .filter(|id| !links.iter().any(|link| link.id == **id))
            .copied()
            .collect();
        for share in ended {
            lock(&inner.viewers).remove(&share);
            if sending.remove(&share).flatten().is_some() {
                say(&mut sink, &FromHost::Close { share }).await?;
            }
        }
        if links.is_empty() {
            sink.close().await?;
            return Ok(());
        }
        for link in links {
            if sending.contains_key(&link.id) {
                continue;
            }
            let (share, token) = (link.id, link.host_token.clone());
            say(&mut sink, &FromHost::Open { share, token }).await?;
            let (events, incoming) = mpsc::unbounded_channel();
            let (inner, out) = (inner.clone(), out.clone());
            let task = tokio::spawn(async move {
                if let Err(error) = send_chat(&inner, link, incoming, &out).await {
                    tracing::warn!(%error, "A shared chat stopped sending");
                    let _ = out.send((share, None)).await;
                }
            });
            sending.insert(share, Some(Sending { events, task }));
        }
        // Until the links may have changed.
        loop {
            tokio::select! {
                // A link that was stopped comes before anything it still had
                // to send, and what the relay says before the next frame.
                biased;
                result = changed.changed() => {
                    result?;
                    break;
                }
                message = stream.next() => {
                    heard = tokio::time::Instant::now();
                    let message = message.context("The relay closed the connection")??;
                    let Message::Text(text) = message else {
                        anyhow::ensure!(!message.is_close(), "The relay closed the connection");
                        continue;
                    };
                    let tell = |share: &Uuid, event| {
                        if let Some(Some(sending)) = sending.get(share) {
                            let _ = sending.events.send(event);
                        }
                    };
                    match serde_json::from_str(&text)? {
                        ToHost::Viewers { share, names, live } => {
                            if let Some(Some(_)) = sending.get(&share) {
                                lock(&inner.viewers).insert(share, names);
                            }
                            tell(&share, Event::Live(live));
                        }
                        ToHost::Refresh { share } => tell(&share, Event::Refresh),
                        ToHost::Saved { share } => tell(&share, Event::Saved(true)),
                        ToHost::SaveFailed { share } => tell(&share, Event::Saved(false)),
                        // Stopped elsewhere. Stopping it here too makes sure
                        // the server has nothing left of it.
                        ToHost::Ended { share } if sending.contains_key(&share) => {
                            for link in inner.links(|link| link.id == share) {
                                inner.mark_stopped(&link)?;
                            }
                        }
                        ToHost::Ended { .. } => {}
                        ToHost::Unknown => {}
                    }
                }
                frame = frames.recv() => {
                    let (share, frame) = frame.context("Senders ended")?;
                    // One from a chat that was stopped meanwhile isn't sent.
                    let Some(Some(_)) = sending.get(&share) else { continue };
                    match frame {
                        Some((op, frame)) => {
                            let started = tokio::time::Instant::now();
                            for piece in pieces(&envelope(op, &share, &frame)) {
                                // Without the rest, the relay drops the frame.
                                anyhow::ensure!(
                                    !changed.has_changed()?
                                        || inner
                                            .links_to_send(inner.account().as_deref())
                                            .iter()
                                            .any(|link| link.id == share),
                                    "The link was stopped while a frame was sent"
                                );
                                write(&mut sink, Message::Binary(piece)).await?;
                            }
                            // Nothing is read meanwhile, so that time isn't silence.
                            heard += started.elapsed();
                        }
                        // Viewers must not be told that it is live.
                        None => {
                            sending.insert(share, None);
                            rested = tokio::time::Instant::now() + REST;
                            lock(&inner.viewers).remove(&share);
                            say(&mut sink, &FromHost::Close { share }).await?;
                        }
                    }
                }
                _ = tokio::time::sleep_until(rested), if sending.values().any(Option::is_none) => {
                    sending.retain(|_, sending| sending.is_some());
                    break;
                }
                // Looked at against the clock, which goes on while the
                // computer sleeps.
                _ = tokio::time::sleep(until(runs_out)) => break,
                _ = tokio::time::sleep_until(heard + SILENCE) => {
                    anyhow::bail!("The relay went quiet");
                }
            }
        }
    }
}

/// How long to wait for the next link to run out, a minute at most.
fn until(runs_out: Option<i64>) -> Duration {
    let left = runs_out.map_or(i64::MAX, |at| at - chrono::Utc::now().timestamp_millis());
    Duration::from_millis(left.clamp(0, 60_000) as u64)
}

async fn say<S>(sink: &mut S, message: &FromHost) -> Result<()>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    write(sink, Message::Text(serde_json::to_string(message)?)).await
}
async fn write<S>(sink: &mut S, message: Message) -> Result<()>
where
    S: futures::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    tokio::time::timeout(Duration::from_secs(30), sink.send(message))
        .await
        .context("The relay took nothing")??;
    Ok(())
}

/// Working out, compressing and sealing a long chat takes a while, so it runs
/// beside the async work.
async fn work<T: Send + 'static>(
    sender: &mut Option<Sender>,
    work: impl FnOnce(&mut Sender) -> Result<T> + Send + 'static,
) -> Result<T> {
    let mut taken = sender.take().context("The sender is gone")?;
    let (taken, result) = tokio::task::spawn_blocking(move || {
        let result = work(&mut taken);
        (taken, result)
    })
    .await?;
    *sender = Some(taken);
    result
}

/// Sends one chat until its link ends or the connection does.
async fn send_chat(
    inner: &Inner,
    link: Link,
    mut events: mpsc::UnboundedReceiver<Event>,
    out: &mpsc::Sender<Outgoing>,
) -> Result<()> {
    let docs = inner.docs.clone();
    let chat = link.chat.clone();
    // Only the watch is kept: it ends when the chat moves to another document,
    // and this starts over with that one.
    let mut transcript = tokio::task::spawn_blocking(move || {
        Ok::<_, crate::EngineError>(docs.open(&chat)?.watch_messages())
    })
    .await??;
    let mut chats = inner.workspace.watch_chats();
    let mut about = inner.about(&link.chat)?;
    let mut sender = Some(Sender::new(link.id, &link.secret)?);
    let mut kept = link.kept.clone();
    let mut live = false;
    // Set while a copy is on its way: what it says.
    let mut keeping: Option<String> = None;
    // When the chat first and last changed since it was kept. A new link gets
    // its first copy right away.
    let now = Instant::now();
    let long_ago = now.checked_sub(LONG_TURN).unwrap_or(now);
    let mut unkept = Some((long_ago, long_ago));
    let mut not_before = now;
    let mut retry = RETRY;
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut changed = true;
    let send = async |op, frame| {
        out.send((link.id, Some((op, frame))))
            .await
            .context("The connection ended")
    };
    loop {
        // The next moment the copy is due.
        let writing = transcript
            .borrow()
            .entries
            .last()
            .is_some_and(|entry| entry.status == Some(MessageStatus::Streaming));
        let keep_at = unkept.filter(|_| keeping.is_none()).map(|(first, last)| {
            let settled = last + if writing { LONG_TURN } else { SETTLED };
            settled.min(first + LONG_TURN).max(not_before)
        });
        tokio::select! {
            result = transcript.changed() => {
                result?;
                transcript.borrow_and_update();
                changed = true;
            }
            result = chats.changed() => {
                result?;
                chats.borrow_and_update();
                let now = inner.about(&link.chat)?;
                if now == about {
                    continue;
                }
                about = now;
                changed = true;
            }
            _ = tick.tick(), if live && changed => {
                changed = false;
                let entries = transcript.borrow_and_update().entries.clone();
                let about = about.clone();
                let frame = work(&mut sender, move |sender| {
                    sender
                        .advance(entries, about)
                        .map(|change: Change| sender.frame(change))
                        .transpose()
                })
                .await?;
                if let Some(frame) = frame {
                    send(Op::Live, frame).await?;
                }
                continue;
            }
            event = events.recv() => match event.context("The connection ended")? {
                Event::Live(now) => {
                    if now && !live {
                        changed = false;
                        let entries = transcript.borrow_and_update().entries.clone();
                        let about = about.clone();
                        let (new, whole) = work(&mut sender, move |sender| {
                            let new = sender.advance(entries, about).is_some();
                            Ok((new, sender.snapshot()?))
                        })
                        .await?;
                        send(Op::Live, whole).await?;
                        live = true;
                        // Taken in here first, but not kept yet.
                        if !new {
                            continue;
                        }
                    } else {
                        live = now;
                        continue;
                    }
                }
                Event::Refresh => {
                    if live {
                        let whole = work(&mut sender, Sender::snapshot).await?;
                        send(Op::Live, whole).await?;
                    }
                    continue;
                }
                Event::Saved(done) => {
                    let Some(said) = keeping.take() else { continue };
                    if done {
                        inner.store.change(link.id, &link.chat, |link| {
                            link.kept = Some(said.clone());
                        })?;
                        kept = Some(said);
                        retry = RETRY;
                    } else {
                        let now = Instant::now();
                        unkept = Some(unkept.unwrap_or((now, now)));
                        not_before = now + retry;
                        retry = (retry * 2).min(RETRY_LIMIT);
                    }
                    continue;
                }
            },
            _ = tokio::time::sleep_until(keep_at.unwrap_or_else(Instant::now).into()), if keep_at.is_some() => {
                unkept = None;
                changed = false;
                let entries = transcript.borrow_and_update().entries.clone();
                let about = about.clone();
                let (frame, copy, says) = work(&mut sender, move |sender| {
                    let change = sender.advance(entries, about);
                    let frame = change
                        .filter(|_| live)
                        .map(|change| sender.frame(change))
                        .transpose()?;
                    let before = sender.seq();
                    let copy = sender.snapshot()?;
                    // Leaving out more old messages is news for viewers too.
                    let frame = if live && sender.seq() != before {
                        Some(copy.clone())
                    } else {
                        frame
                    };
                    Ok((frame, copy, sender.fingerprint()?))
                })
                .await?;
                if let Some(frame) = frame {
                    send(Op::Live, frame).await?;
                }
                if kept.as_ref() != Some(&says) {
                    // Until the answer, nobody knows which copy is kept.
                    kept = None;
                    inner.store.change(link.id, &link.chat, |link| link.kept = None)?;
                    keeping = Some(says);
                    send(Op::Save, copy).await?;
                }
                continue;
            }
        }
        // The chat or its title changed.
        let now = Instant::now();
        unkept = Some((unkept.map_or(now, |(first, _)| first), now));
    }
}
