//! A connector with nothing to do asks all day whether there is something. It
//! is answered from memory until a request changes, so a computer that is only
//! switched on costs the database one small write per task and [`REFRESH`]
//! (EGRESS-5).
use super::{connector::Action, *};
use crate::routes::bridge_proof::Proof;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How often an offer that is still there is written again. Apps show a
/// computer as connected for [`OFFER_SECS`] after the last write, which leaves
/// room for one wait and a slow request.
pub(super) const REFRESH: Duration = Duration::from_secs(40);
pub(super) const OFFER_SECS: i32 = 75;
/// A wait that would leave the last write older than this writes it first, so
/// two waits ([`protocol::CONNECTOR_WAIT_MS`]) share one write.
pub(super) const STANDS: Duration = Duration::from_secs(60);
/// Changes are pushed; still, nothing is answered from memory longer than this
/// after it was read.
const TRUST: Duration = Duration::from_secs(10 * 60);
/// As long as the database keeps a proof (`bridge_proof::consume`).
const PROOF_KEPT: Duration = Duration::from_secs(5 * 60);
/// Above these the oldest go: at worst their next request reads the database.
const MAX_TASKS: usize = 20_000;
const MAX_PROOFS: usize = 200_000;

#[derive(Default)]
pub(crate) struct Quiet {
    /// Counts the changes to any computer request, grant or enrollment.
    changes: AtomicU64,
    known: Mutex<Known>,
}
#[derive(Default)]
struct Known {
    tasks: HashMap<Key, Task>,
    /// Proofs accepted without the database, by when. It never saw them, so
    /// both paths look here.
    proofs: HashMap<(String, String), Instant>,
    swept: Option<Instant>,
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    owner: String,
    thumbprint: String,
    task: uuid::Uuid,
}
impl Key {
    fn of(owner: &str, thumbprint: &str, task: uuid::Uuid) -> Self {
        Self {
            owner: owner.to_owned(),
            thumbprint: thumbprint.to_owned(),
            task,
        }
    }
}
struct Task {
    device: String,
    /// The offer as last written, and when.
    offer: Option<(Offer, Instant)>,
    /// When nothing was found to claim, at which count of changes.
    empty: Option<(u64, Instant)>,
}
#[derive(Clone, PartialEq, Eq)]
struct Offer {
    dynamic: bool,
    command: String,
    cwd: String,
    user: String,
}
/// What an idle connector's request comes down to.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Idle {
    /// The offer stands as written.
    Offered,
    /// The same offer; its last write gets old.
    Renew { device: String },
    /// Nothing to claim.
    Empty,
}

impl Offer {
    fn of(action: &Action) -> Option<Self> {
        match action {
            Action::Offer {
                dynamic,
                command,
                cwd,
                user,
                ..
            } => Some(Self {
                dynamic: *dynamic,
                command: command.clone(),
                cwd: cwd.clone(),
                user: user.clone(),
            }),
            _ => None,
        }
    }
}
impl Action {
    pub(super) fn task(&self) -> uuid::Uuid {
        match self {
            Self::Offer { task, .. }
            | Self::Claim { task }
            | Self::Wait { task, .. }
            | Self::Check { task, .. }
            | Self::Finish { task, .. } => *task,
        }
    }
}

impl Quiet {
    /// Something a waiting connector may have to hear of is committed.
    pub(crate) fn changed(&self) {
        self.changes.fetch_add(1, Ordering::SeqCst);
    }
    /// Taken before reading, so a change during the read is not missed.
    pub(super) fn count(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }
    fn known(&self) -> std::sync::MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The answer, if this request changes nothing and memory has it. The
    /// proof is then used up.
    pub(super) fn answer(
        &self,
        owner: &str,
        proof: &Proof,
        action: &Action,
    ) -> Result<Option<Idle>, ApiError> {
        let now = Instant::now();
        let count = self.count();
        let mut known = self.known();
        known.unused(proof)?;
        let key = Key::of(owner, &proof.thumbprint, action.task());
        let Some(task) = known.tasks.get(&key) else {
            return Ok(None);
        };
        // An enrollment that ended counts as a change.
        let empty = matches!(task.empty, Some((at, when)) if at == count && now - when < TRUST);
        let idle = match action {
            Action::Offer { .. } if empty => match &task.offer {
                Some((offer, _)) if Some(offer) != Offer::of(action).as_ref() => return Ok(None),
                Some((_, when)) if now - *when < REFRESH => Idle::Offered,
                Some(_) => Idle::Renew {
                    device: task.device.clone(),
                },
                None => return Ok(None),
            },
            Action::Claim { .. } | Action::Wait { .. } if empty => Idle::Empty,
            _ => return Ok(None),
        };
        known.sweep(now);
        if known.proofs.len() >= MAX_PROOFS {
            return Ok(None);
        }
        known
            .proofs
            .insert((proof.thumbprint.clone(), proof.jti.clone()), now);
        Ok(Some(idle))
    }

    /// `Err` when `proof` was already accepted here.
    pub(super) fn unused(&self, proof: &Proof) -> Result<(), ApiError> {
        self.known().unused(proof)
    }

    /// `offer` was written for enrollment `device`.
    pub(super) fn offered(&self, owner: &str, thumbprint: &str, device: &str, offer: &Action) {
        self.keep(owner, thumbprint, device, offer.task(), |task| {
            task.offer = Offer::of(offer).map(|offer| (offer, Instant::now()));
        });
    }
    /// The computer that offers `task`, and how long ago that was written.
    pub(super) fn written(
        &self,
        owner: &str,
        thumbprint: &str,
        task: uuid::Uuid,
    ) -> Option<(String, Duration)> {
        let known = self.known();
        let task = known.tasks.get(&Key::of(owner, thumbprint, task))?;
        let (_, at) = task.offer.as_ref()?;
        Some((task.device.clone(), at.elapsed()))
    }
    /// The offer of `task` was written again as it was.
    pub(super) fn renewed(&self, owner: &str, thumbprint: &str, task: uuid::Uuid) {
        let mut known = self.known();
        let task = known.tasks.get_mut(&Key::of(owner, thumbprint, task));
        if let Some((_, at)) = task.and_then(|task| task.offer.as_mut()) {
            *at = Instant::now();
        }
    }
    /// Nothing was there for `task` to claim; `count` is from before the read.
    pub(super) fn empty(
        &self,
        owner: &str,
        thumbprint: &str,
        device: &str,
        task: uuid::Uuid,
        count: u64,
    ) {
        self.keep(owner, thumbprint, device, task, |task| {
            task.empty = Some((count, Instant::now()));
        });
    }
    fn keep(
        &self,
        owner: &str,
        thumbprint: &str,
        device: &str,
        task: uuid::Uuid,
        set: impl FnOnce(&mut Task),
    ) {
        let mut known = self.known();
        known.sweep(Instant::now());
        let key = Key::of(owner, thumbprint, task);
        if known.tasks.len() >= MAX_TASKS && !known.tasks.contains_key(&key) {
            return;
        }
        let task = known.tasks.entry(key).or_insert_with(|| Task {
            device: device.to_owned(),
            offer: None,
            empty: None,
        });
        if task.device != device {
            *task = Task {
                device: device.to_owned(),
                offer: None,
                empty: None,
            };
        }
        set(task);
    }
}

impl Known {
    fn unused(&self, proof: &Proof) -> Result<(), ApiError> {
        if self
            .proofs
            .contains_key(&(proof.thumbprint.clone(), proof.jti.clone()))
        {
            return Err(ApiError::unauthorized("bridge_proof_replayed"));
        }
        Ok(())
    }
    /// Forget what no longer counts, at most twice a minute.
    fn sweep(&mut self, now: Instant) {
        if self
            .swept
            .is_some_and(|at| now - at < Duration::from_secs(30))
        {
            return;
        }
        self.swept = Some(now);
        self.proofs.retain(|_, at| now - *at < PROOF_KEPT);
        self.tasks
            .retain(|_, task| task.offer.as_ref().is_some_and(|(_, at)| now - *at < TRUST));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proof(jti: &str) -> Proof {
        Proof {
            thumbprint: "key".into(),
            jti: jti.into(),
        }
    }
    fn offer(task: uuid::Uuid, cwd: &str) -> Action {
        Action::Offer {
            task,
            dynamic: true,
            command: "zsh".into(),
            cwd: cwd.into(),
            user: "ada".into(),
        }
    }

    #[test]
    fn an_idle_connector_is_answered_from_memory_until_something_changes() {
        let quiet = Quiet::default();
        let task = uuid::Uuid::new_v4();
        let mut jti = 0;
        let mut ask = |owner: &str, action: &Action| {
            jti += 1;
            quiet
                .answer(owner, &proof(&jti.to_string()), action)
                .unwrap()
        };
        let wait = Action::Wait { task, wait_ms: 1 };
        // Nothing is known before the database was read once.
        assert_eq!(ask("ada", &offer(task, "/")), None);
        assert_eq!(ask("ada", &wait), None);
        let count = quiet.count();
        quiet.offered("ada", "key", "mac", &offer(task, "/"));
        assert_eq!(ask("ada", &Action::Claim { task }), None);
        quiet.empty("ada", "key", "mac", task, count);
        assert_eq!(ask("ada", &offer(task, "/")), Some(Idle::Offered));
        assert_eq!(ask("ada", &Action::Claim { task }), Some(Idle::Empty));
        assert_eq!(ask("ada", &wait), Some(Idle::Empty));
        // Another folder is another offer, another person knows nothing, and
        // what reports on a run always reaches the database.
        assert_eq!(ask("ada", &offer(task, "/tmp")), None);
        assert_eq!(ask("bruno", &wait), None);
        let check = Action::Check {
            task,
            request: task,
            output: None,
        };
        assert_eq!(ask("ada", &check), None);
        // A request was approved, or this computer was removed.
        quiet.changed();
        assert_eq!(ask("ada", &wait), None);
        assert_eq!(ask("ada", &Action::Claim { task }), None);
        assert_eq!(ask("ada", &offer(task, "/")), None);
        // A read that began before the change does not count after it.
        quiet.empty("ada", "key", "mac", task, count);
        assert_eq!(ask("ada", &wait), None);
    }

    #[test]
    fn an_offer_whose_write_gets_old_is_renewed_for_its_computer() {
        let quiet = Quiet::default();
        let task = uuid::Uuid::new_v4();
        quiet.offered("ada", "key", "mac", &offer(task, "/"));
        quiet.empty("ada", "key", "mac", task, quiet.count());
        for known in quiet.known().tasks.values_mut() {
            known.offer.as_mut().unwrap().1 -= REFRESH;
        }
        let renew = quiet.answer("ada", &proof("1"), &offer(task, "/")).unwrap();
        assert_eq!(
            renew,
            Some(Idle::Renew {
                device: "mac".into()
            })
        );
        // Written again, it stands; the database keeps it longer than that.
        quiet.offered("ada", "key", "mac", &offer(task, "/"));
        let stands = quiet.answer("ada", &proof("2"), &offer(task, "/")).unwrap();
        assert_eq!(stands, Some(Idle::Offered));
        let kept = Duration::from_secs(OFFER_SECS as u64);
        assert!(REFRESH + Duration::from_millis(u64::from(protocol::MAX_WAIT_MS)) < kept);
        // Two waits of an idle connector share one write.
        let wait = Duration::from_millis(u64::from(protocol::CONNECTOR_WAIT_MS));
        assert!(wait * 2 < STANDS && STANDS < kept);
    }

    #[test]
    fn a_waiting_connector_keeps_its_offer_written() {
        let quiet = Quiet::default();
        let task = uuid::Uuid::new_v4();
        // Never offered here, after a restart say: offer it again.
        assert_eq!(quiet.written("ada", "key", task), None);
        quiet.offered("ada", "key", "mac", &offer(task, "/"));
        for known in quiet.known().tasks.values_mut() {
            known.offer.as_mut().unwrap().1 -= STANDS;
        }
        let (device, age) = quiet.written("ada", "key", task).unwrap();
        assert!(device == "mac" && age >= STANDS);
        assert_eq!(quiet.written("bruno", "key", task), None);
        quiet.renewed("ada", "key", task);
        assert!(quiet.written("ada", "key", task).unwrap().1 < REFRESH);
    }

    #[test]
    fn a_proof_accepted_from_memory_is_used_up_for_everything() {
        let quiet = Quiet::default();
        let task = uuid::Uuid::new_v4();
        quiet.offered("ada", "key", "mac", &offer(task, "/"));
        quiet.empty("ada", "key", "mac", task, quiet.count());
        let claim = Action::Claim { task };
        let once = proof("once");
        assert!(quiet.unused(&once).is_ok());
        assert_eq!(
            quiet.answer("ada", &once, &claim).unwrap(),
            Some(Idle::Empty)
        );
        assert!(quiet.answer("ada", &once, &claim).is_err());
        quiet.changed();
        assert!(quiet.answer("ada", &once, &claim).is_err());
        assert!(quiet.unused(&once).is_err());
    }
}
