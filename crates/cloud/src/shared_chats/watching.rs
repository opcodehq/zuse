//! What one person with the link open is sent next, and when.
//!
//! The chat as the computer sends it, or the copy kept for when the computer
//! is away. [`Watching::next`] decides, and the socket only writes it out.
use super::{
    Saved,
    relay::{Held, Over, Place, Viewer},
};
use crate::{error::ApiError, objects::Objects};
use std::{collections::VecDeque, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    sync::AcquireError,
    time::{Sleep, sleep, timeout},
};
use zuse_protocol::shared_chats::{Header, MAX_FRAME, ToViewer};

/// How long a viewer waits for the computer before it gets the kept copy.
const FIRST_FRAME: Duration = Duration::from_secs(5);
/// How long a viewer waits for its turn to read the kept copy, and for memory.
const LOAD: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub(super) enum Step {
    Say(ToViewer),
    Frame(Arc<Held>),
    /// Nothing follows, and this says why.
    Over(Over),
}

pub(super) struct Watching {
    viewer: Viewer,
    objects: Arc<dyn Objects>,
    /// Whose link it is, and whose memory its kept copy counts toward.
    account: String,
    /// The last frame sent, or about to be.
    place: Option<Place>,
    steps: VecDeque<Step>,
    patience: Pin<Box<Sleep>>,
    waited: bool,
    /// The kept copy this viewer has seen or didn't need.
    seen: Option<Saved>,
    told: Option<ToViewer>,
    /// Whether what the viewer has is from now, and if not, from when.
    worth: (bool, Option<i64>),
}

impl Watching {
    /// `place` is the last frame the viewer already has.
    pub(super) fn new(
        viewer: Viewer,
        objects: Arc<dyn Objects>,
        account: String,
        place: Option<Place>,
    ) -> Self {
        Self {
            viewer,
            objects,
            account,
            place,
            steps: VecDeque::new(),
            patience: Box::pin(sleep(FIRST_FRAME)),
            waited: false,
            seen: None,
            told: None,
            worth: (false, None),
        }
    }

    /// Asked before each part of a frame is sent, which counts it. `false`
    /// when the link is over: the rest isn't sent, and [`Self::next`] says why.
    pub(super) fn may_send(&self, bytes: usize) -> bool {
        let open = self.viewer.over().is_none();
        if open {
            self.viewer.count(bytes);
        }
        open
    }

    /// Waits until there is something to send. `None` when the kept copy can't
    /// be read now: closing makes the page ask again.
    pub(super) async fn next(&mut self) -> Option<Step> {
        loop {
            if let Some(last) = self.viewer.over() {
                return Some(Step::Over(last));
            }
            if let Some(step) = self.steps.pop_front() {
                return Some(step);
            }
            let next = self.viewer.next(self.place);
            // That took in every change so far, this one too if it just came.
            if self.viewer.over().is_some() {
                continue;
            }
            // Said first when frames follow or there is nothing to say more about.
            if next.log.is_none() || !next.frames.is_empty() {
                if !next.current && self.worth.0 {
                    self.worth = (false, None);
                }
                self.say(next.online);
            }
            self.steps.extend(next.frames.into_iter().map(Step::Frame));
            self.place = next.place;
            if let Some(at) = next.log {
                self.worth = (next.current, (!next.current).then_some(at));
                self.say(next.online);
            }
            if !self.steps.is_empty() {
                continue;
            }
            // Someone new gets the copy when the computer is away or slow;
            // someone who has the chat only once the computer stays away.
            let wants_copy = match self.place {
                None => self.waited || !next.online,
                Some(_) => self.waited && !next.online,
            };
            if next.log.is_none()
                && wants_copy
                && let Some(saved) = next.saved
                && self.seen.as_ref() != Some(&saved)
            {
                // Storage can be slow, and something better may come meanwhile.
                let read = tokio::select! {
                    read = self.read(&saved) => read,
                    () = self.viewer.unwanted(&saved) => continue,
                };
                match read {
                    Ok(Some(copy)) => self.take_copy(copy, saved, next.online)?,
                    _ if !self.viewer.wants(&saved) => {}
                    _ => return None,
                }
                continue;
            }
            tokio::select! {
                () = self.viewer.changed() => {}
                () = &mut self.patience, if !self.waited => self.waited = true,
            }
        }
    }

    /// Tells the viewer what it has is worth, if that changed.
    fn say(&mut self, online: bool) {
        let (current, as_of) = self.worth;
        let state = ToViewer::State {
            online,
            current,
            as_of,
        };
        if self.told.as_ref() != Some(&state) {
            self.told = Some(state.clone());
            self.steps.push_back(Step::Say(state));
        }
    }

    fn take_copy(&mut self, copy: Arc<Held>, saved: Saved, online: bool) -> Option<()> {
        let header = Header::decode(&copy.bytes)?;
        let place = Some((header.stream, header.seq));
        // Never back to something older than what is on screen.
        if self.place < place {
            self.steps.push_back(Step::Frame(copy));
            self.place = place;
        }
        if self.place == place {
            self.worth = (false, Some(saved.at));
            self.say(online);
        }
        self.seen = Some(saved);
        Some(())
    }

    /// The kept copy, read from storage once however many people want it.
    /// `None` when it is gone or isn't wanted anymore.
    async fn read(&self, saved: &Saved) -> Result<Option<Arc<Held>>, ApiError> {
        let full = || ApiError::unavailable("shared_chat_capacity");
        // Whoever can't have it soon asks again later, and waits outside.
        let mut copy = timeout(LOAD, self.viewer.copy().lock())
            .await
            .map_err(|_| full())?;
        if !self.viewer.wants(saved) {
            copy.take_if(|(key, _)| *key == saved.key);
            return Ok(None);
        }
        if let Some((key, held)) = &*copy
            && *key == saved.key
        {
            return Ok(Some(held.clone()));
        }
        *copy = None;
        // Room for the largest there is, given back once its size is known.
        let limits = self.viewer.memory_for(&self.account);
        let mut reserved = timeout(LOAD, async {
            let mut reserved = Vec::new();
            for limit in limits {
                reserved.push(limit.acquire_many_owned(MAX_FRAME as u32).await?);
            }
            Ok::<_, AcquireError>(reserved)
        })
        .await
        .map_err(|_| full())?
        .map_err(|_| full())?;
        let Some(bytes) = self.objects.get_archive(&saved.key).await? else {
            return Ok(None);
        };
        self.viewer.count(bytes.len());
        let memory: Option<Vec<_>> = reserved
            .iter_mut()
            .map(|memory| memory.split(bytes.len()))
            .collect();
        let memory = memory.ok_or_else(|| ApiError::unavailable("shared_chat_invalid"))?;
        let held = Held::new(bytes.into(), memory);
        if !self.viewer.wants(saved) {
            return Ok(None);
        }
        *copy = Some((saved.key.clone(), held.clone()));
        Ok(Some(held))
    }
}
