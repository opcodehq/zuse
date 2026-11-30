//! Client bookkeeping for attention changes, shared by every surface that
//! writes them (the browser mirrors it in `attention-model.ts`).
//!
//! Each target has at most one change on the wire. A choice made while one is
//! unresolved waits as the target's single queued intent (a newer choice
//! replaces it) and is sent only once the base version is known: right after
//! the earlier change was confirmed (expected = that change), or after it was
//! definitively rejected (expected = what it expected). A conflict drops the
//! queued intent; it was made against a state another device replaced.
//!
//! A change whose reply was lost stays pending, still shown, and keeps its
//! queued intent. A snapshot proves it applied when it holds its id; nothing
//! else in a snapshot proves anything (the request may still be executing, or
//! the snapshot may be buffered or older than the version the change was
//! based on). So the next snapshot after the loss either confirms it or sends
//! the identical change again. That request is conditional and idempotent: a
//! duplicate of an applied change is acknowledged as a no-op, a stale base is
//! refused as a conflict, so the engine's definitive reply decides it and no
//! copy can overwrite newer intent.
//!
//! A stale reply, a timeout or a reconnect therefore can't undo newer intent.

use super::{AttentionChange, AttentionEntry, AttentionPolicy, AttentionTarget, policy_for};

/// How the engine answered one change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    /// The precondition failed: the target changed elsewhere.
    Conflict,
    /// Any other definitive refusal; nothing was stored.
    Rejected,
    /// The connection failed after sending; it may or may not have landed.
    Lost,
}

/// What a client does next for a target.
#[derive(Debug, Clone, PartialEq)]
pub enum Next<M> {
    /// Nothing more (the reply was stale, or the change is still pending).
    Idle,
    /// Send this lost change again, unchanged (see the module docs).
    Resend(AttentionChange),
    /// The change resolved as described; `meta` is what the caller attached.
    Resolved {
        change: AttentionChange,
        meta: M,
        outcome: Outcome,
        /// A queued intent was discarded because its base no longer holds.
        dropped: bool,
        /// The queued intent to send now, rebased on the known version.
        send: Option<(AttentionChange, M)>,
    },
}

#[derive(Debug, Clone)]
struct Inflight<M> {
    change: AttentionChange,
    meta: M,
    /// Snapshot count when the reply was lost; any later snapshot decides it.
    lost_at: Option<u64>,
}

#[derive(Debug, Clone)]
struct Slot<M> {
    target: AttentionTarget,
    inflight: Inflight<M>,
    queued: Option<(AttentionPolicy, M)>,
}

/// Why an Undo was not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoRefused {
    /// A newer choice for the target is still being confirmed.
    Pending,
    /// The version Undo would replace is no longer the stored one.
    Superseded,
}

#[derive(Debug, Clone)]
pub struct ChangeQueue<M> {
    slots: Vec<Slot<M>>,
    snapshots: u64,
}

impl<M> Default for ChangeQueue<M> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            snapshots: 0,
        }
    }
}

impl<M: Clone> ChangeQueue<M> {
    /// The latest unconfirmed intent per target, overlaid on stored entries.
    pub fn overlay(&self) -> impl Iterator<Item = AttentionEntry> + '_ {
        self.slots.iter().map(|slot| AttentionEntry {
            target: slot.target.clone(),
            policy: slot
                .queued
                .as_ref()
                .map_or(&slot.inflight.change.policy, |(policy, _)| policy)
                .clone(),
        })
    }

    pub fn pending(&self, target: &AttentionTarget) -> bool {
        self.slots.iter().any(|slot| &slot.target == target)
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Record a new choice. Returns the change to send now, or `None` when it
    /// waits behind an unresolved one (replacing any earlier queued intent).
    pub fn begin(
        &mut self,
        target: &AttentionTarget,
        policy: AttentionPolicy,
        meta: M,
        stored: &[AttentionEntry],
    ) -> Option<AttentionChange> {
        if let Some(slot) = self.slots.iter_mut().find(|slot| &slot.target == target) {
            slot.queued = Some((policy, meta));
            return None;
        }
        let change = AttentionChange {
            target: target.clone(),
            policy,
            expected_change_id: policy_for(stored, target).map(|p| p.change_id().to_owned()),
        };
        self.slots.push(Slot {
            target: target.clone(),
            inflight: Inflight {
                change: change.clone(),
                meta,
                lost_at: None,
            },
            queued: None,
        });
        Some(change)
    }

    /// Undo replaces exactly the version it wrote, and only while that is
    /// still the stored one and no newer local choice is in flight.
    pub fn begin_undo(
        &mut self,
        target: &AttentionTarget,
        policy: AttentionPolicy,
        meta: M,
        written: &str,
        stored: &[AttentionEntry],
    ) -> Result<AttentionChange, UndoRefused> {
        if self.pending(target) {
            return Err(UndoRefused::Pending);
        }
        if policy_for(stored, target).map(AttentionPolicy::change_id) != Some(written) {
            return Err(UndoRefused::Superseded);
        }
        let change = AttentionChange {
            target: target.clone(),
            policy,
            expected_change_id: Some(written.to_owned()),
        };
        self.slots.push(Slot {
            target: target.clone(),
            inflight: Inflight {
                change: change.clone(),
                meta,
                lost_at: None,
            },
            queued: None,
        });
        Ok(change)
    }

    /// Apply the engine's answer for `change_id`. Replies for changes this
    /// queue no longer tracks (already decided by a snapshot, or from before
    /// a reset) are ignored.
    pub fn resolve(&mut self, change_id: &str, outcome: Outcome) -> Next<M> {
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.inflight.change.policy.change_id() == change_id)
        else {
            return Next::Idle;
        };
        if outcome == Outcome::Lost {
            self.slots[index].inflight.lost_at = Some(self.snapshots);
            return Next::Idle;
        }
        self.decide(index, outcome)
    }

    /// A snapshot of the stored policies arrived (watch frame or mutation
    /// reply, from the same account/organization). Decides changes it proves
    /// applied and re-sends lost ones it can't decide; it never treats
    /// absence or a different version as failure, so its ordering relative to
    /// the requests does not matter.
    pub fn reconcile(&mut self, stored: &[AttentionEntry]) -> Vec<Next<M>> {
        self.snapshots += 1;
        let snapshots = self.snapshots;
        let mut out = Vec::new();
        let mut index = 0;
        while index < self.slots.len() {
            let slot = &mut self.slots[index];
            let current = policy_for(stored, &slot.target).map(AttentionPolicy::change_id);
            let change = &slot.inflight.change;
            let lost = slot.inflight.lost_at.is_some_and(|at| at < snapshots);
            let decided = if current == Some(change.policy.change_id()) {
                Some(Outcome::Applied)
            } else {
                // Still on the wire, its reply decides it; lost, the identical
                // conditional request goes out again and its reply decides.
                if lost {
                    slot.inflight.lost_at = None;
                    out.push(Next::Resend(change.clone()));
                }
                None
            };
            match decided {
                Some(outcome) => {
                    let len = self.slots.len();
                    out.push(self.decide(index, outcome));
                    if self.slots.len() == len {
                        index += 1;
                    }
                }
                None => index += 1,
            }
        }
        out
    }

    fn decide(&mut self, index: usize, outcome: Outcome) -> Next<M> {
        let slot = self.slots.remove(index);
        let Inflight { change, meta, .. } = slot.inflight;
        let base = match outcome {
            Outcome::Applied => Some(Some(change.policy.change_id().to_owned())),
            Outcome::Rejected => Some(change.expected_change_id.clone()),
            Outcome::Conflict | Outcome::Lost => None,
        };
        let mut dropped = false;
        let send = match (slot.queued, base) {
            (Some((policy, queued_meta)), Some(expected)) => {
                let next = AttentionChange {
                    target: slot.target.clone(),
                    policy,
                    expected_change_id: expected,
                };
                self.slots.insert(
                    index,
                    Slot {
                        target: slot.target,
                        inflight: Inflight {
                            change: next.clone(),
                            meta: queued_meta.clone(),
                            lost_at: None,
                        },
                        queued: None,
                    },
                );
                Some((next, queued_meta))
            }
            (Some(_), None) => {
                dropped = true;
                None
            }
            (None, _) => None,
        };
        Next::Resolved {
            change,
            meta,
            outcome,
            dropped,
            send,
        }
    }

    /// Account/organization (runtime) switch: nothing carries over, and late
    /// replies for the old scope find nothing to resolve.
    pub fn reset(&mut self) {
        self.slots.clear();
        self.snapshots = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> AttentionTarget {
        AttentionTarget::thread("t")
    }
    fn settled(id: &str) -> AttentionPolicy {
        AttentionPolicy::Settled {
            change_id: id.into(),
        }
    }
    fn active(id: &str) -> AttentionPolicy {
        AttentionPolicy::Active {
            change_id: id.into(),
        }
    }
    fn stored(policy: AttentionPolicy) -> Vec<AttentionEntry> {
        vec![AttentionEntry {
            target: target(),
            policy,
        }]
    }
    fn shown(queue: &ChangeQueue<()>) -> Vec<String> {
        queue
            .overlay()
            .map(|e| e.policy.change_id().to_owned())
            .collect()
    }

    #[test]
    fn later_choices_wait_and_rebase_on_the_confirmed_version() {
        let mut q = ChangeQueue::<()>::default();
        let base = stored(active("v0"));
        let first = q.begin(&target(), settled("a"), (), &base).unwrap();
        assert_eq!(first.expected_change_id.as_deref(), Some("v0"));
        // Two quick choices while `a` is unresolved: only the latest waits.
        assert_eq!(q.begin(&target(), active("b"), (), &base), None);
        assert_eq!(q.begin(&target(), settled("c"), (), &base), None);
        assert_eq!(shown(&q), ["c"]);
        let Next::Resolved { send, dropped, .. } = q.resolve("a", Outcome::Applied) else {
            panic!("decided")
        };
        assert!(!dropped);
        let (next, ()) = send.unwrap();
        assert_eq!(next.policy.change_id(), "c");
        assert_eq!(next.expected_change_id.as_deref(), Some("a"));
        // A duplicate or stale reply for `a` changes nothing.
        assert_eq!(q.resolve("a", Outcome::Rejected), Next::Idle);
        assert_eq!(shown(&q), ["c"]);
    }

    #[test]
    fn accepted_but_ack_lost_then_newer_choice_waits_for_the_snapshot() {
        let mut q = ChangeQueue::<()>::default();
        let base = stored(active("v0"));
        q.begin(&target(), settled("a"), (), &base).unwrap();
        assert_eq!(q.resolve("a", Outcome::Lost), Next::Idle);
        // Still shown; the newer choice is not sent against an unknown base.
        assert_eq!(shown(&q), ["a"]);
        assert_eq!(q.begin(&target(), active("b"), (), &base), None);
        assert_eq!(shown(&q), ["b"]);
        // The reconnect snapshot shows `a` landed: `b` goes out against it.
        let decided = q.reconcile(&stored(settled("a")));
        let [Next::Resolved { outcome, send, .. }] = decided.as_slice() else {
            panic!("{decided:?}")
        };
        assert_eq!(*outcome, Outcome::Applied);
        let (next, ()) = send.clone().unwrap();
        assert_eq!(next.expected_change_id.as_deref(), Some("a"));
        assert_eq!(next.policy.change_id(), "b");
    }

    #[test]
    fn absence_never_proves_a_lost_change_failed_and_queued_intent_still_wins() {
        let mut q = ChangeQueue::<()>::default();
        let base = stored(active("v0"));
        q.begin(&target(), settled("a"), (), &base).unwrap();
        // Accepted and still executing when the connection drops.
        q.resolve("a", Outcome::Lost);
        q.begin(&target(), active("b"), (), &base);
        // A stale/early reconnect snapshot lacks `a`: nothing is discarded;
        // `a` goes out again, unchanged, and `b` keeps waiting.
        let decided = q.reconcile(&base);
        let [Next::Resend(again)] = decided.as_slice() else {
            panic!("{decided:?}")
        };
        assert_eq!(again.policy.change_id(), "a");
        assert_eq!(again.expected_change_id.as_deref(), Some("v0"));
        assert_eq!(shown(&q), ["b"], "the latest intent stays shown");
        // The original request lands meanwhile; the resend is then an
        // idempotent no-op that the engine acknowledges.
        let Next::Resolved { send, .. } = q.resolve("a", Outcome::Applied) else {
            panic!()
        };
        let (next, ()) = send.unwrap();
        assert_eq!(next.expected_change_id.as_deref(), Some("a"));
        assert_eq!(next.policy.change_id(), "b");
        // `b` lands; the old `a` can never resurrect (its precondition, v0,
        // no longer holds), and its stale outcomes are ignored.
        let Next::Resolved { .. } = q.resolve("b", Outcome::Applied) else {
            panic!()
        };
        assert!(q.is_empty());
        assert_eq!(q.resolve("a", Outcome::Applied), Next::Idle);
        assert!(q.reconcile(&stored(active("b"))).is_empty());
    }

    #[test]
    fn stale_or_different_snapshots_never_discard_a_lost_change_or_its_queue() {
        let mut q = ChangeQueue::<()>::default();
        // Based on v5; accepted and still executing when the connection drops.
        let base = stored(active("v5"));
        q.begin(&target(), settled("a"), (), &base).unwrap();
        q.resolve("a", Outcome::Lost);
        q.begin(&target(), active("b"), (), &base);
        // A buffered snapshot from before v5 (v4) proves nothing: resend.
        let decided = q.reconcile(&stored(active("v4")));
        assert!(matches!(decided.as_slice(), [Next::Resend(c)] if c.policy.change_id() == "a"));
        assert_eq!(shown(&q), ["b"]);
        // The resend is refused only by the engine's definitive reply; the
        // target really changed elsewhere, so the queued choice is dropped.
        let Next::Resolved { dropped, send, .. } = q.resolve("a", Outcome::Conflict) else {
            panic!()
        };
        assert!(dropped && send.is_none() && q.is_empty());

        // A different id from a snapshot can't decide it either; if the old
        // request then lands, the queued newer choice still wins.
        q.begin(&target(), settled("c"), (), &base).unwrap();
        q.resolve("c", Outcome::Lost);
        q.begin(&target(), active("d"), (), &base);
        assert!(matches!(
            q.reconcile(&stored(settled("unrelated"))).as_slice(),
            [Next::Resend(_)]
        ));
        let Next::Resolved { send, .. } = q.resolve("c", Outcome::Applied) else {
            panic!()
        };
        assert_eq!(send.unwrap().0.expected_change_id.as_deref(), Some("c"));
        q.resolve("d", Outcome::Applied);
        assert!(q.is_empty());
    }

    #[test]
    fn a_pending_change_is_not_decided_by_a_snapshot_that_lacks_it() {
        // A slow (timed out, not lost) request may still land.
        let mut q = ChangeQueue::<()>::default();
        let base = stored(active("v0"));
        q.begin(&target(), settled("a"), (), &base).unwrap();
        assert!(q.reconcile(&base).is_empty());
        assert_eq!(shown(&q), ["a"]);
        // Its id in a snapshot decides it before any reply.
        assert_eq!(q.reconcile(&stored(settled("a"))).len(), 1);
        assert_eq!(q.resolve("a", Outcome::Applied), Next::Idle);
    }

    #[test]
    fn conflicts_drop_queued_intent_and_rejections_rebase_it() {
        let mut q = ChangeQueue::<()>::default();
        let base = stored(active("v0"));
        q.begin(&target(), settled("a"), (), &base);
        q.begin(&target(), active("b"), (), &base);
        let Next::Resolved { dropped, send, .. } = q.resolve("a", Outcome::Conflict) else {
            panic!()
        };
        assert!(dropped && send.is_none() && q.is_empty());

        q.begin(&target(), settled("c"), (), &base);
        q.begin(&target(), active("d"), (), &base);
        let Next::Resolved { send, .. } = q.resolve("c", Outcome::Rejected) else {
            panic!()
        };
        assert_eq!(send.unwrap().0.expected_change_id.as_deref(), Some("v0"));
    }

    #[test]
    fn undo_is_refused_while_newer_intent_is_pending_or_after_supersession() {
        let mut q = ChangeQueue::<()>::default();
        let after = stored(settled("a"));
        q.begin(&target(), active("b"), (), &after);
        assert_eq!(
            q.begin_undo(&target(), active("u"), (), "a", &after),
            Err(UndoRefused::Pending)
        );
        q.resolve("b", Outcome::Applied);
        let now = stored(active("b"));
        assert_eq!(
            q.begin_undo(&target(), active("u"), (), "a", &now),
            Err(UndoRefused::Superseded)
        );
        let undo = q
            .begin_undo(&target(), settled("u"), (), "b", &now)
            .unwrap();
        assert_eq!(undo.expected_change_id.as_deref(), Some("b"));
    }

    #[test]
    fn reset_forgets_every_change_so_old_scope_replies_are_ignored() {
        let mut q = ChangeQueue::<()>::default();
        q.begin(&target(), settled("a"), (), &[]);
        q.reset();
        assert!(q.is_empty());
        assert_eq!(q.resolve("a", Outcome::Applied), Next::Idle);
    }
}
