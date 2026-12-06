//! Changes made here that the server has not confirmed yet, shown over its
//! lists until it does.
//!
//! A chat created here, or archived or restored here, shows at once. Lists
//! that arrive after that may still predate the change: one read before the
//! create landed lacks the new chat, one read before the archive landed
//! shows it active. Every list goes through [`Overlay::merge`], which keeps
//! each change shown over such lists by one set of rules:
//!
//! - A created record holds until a fresh list has it.
//! - An archive (or restore) holds until the server accepted its write and
//!   the latest fresh list agrees or no longer lists the record. A failed
//!   write takes it back.
//! - Where a list can lag for good (the record changed elsewhere), the
//!   record type's [`Policy`] bounds how long an accepted change holds
//!   against fresh lists that disagree; then the server's list wins.
//!
//! Saved (provisional) lists get the overlay but confirm nothing. Ordering
//! lists against each other is the caller's job.
use std::time::{Duration, Instant};

/// A record a server lists, under the same key in every list.
pub(crate) trait Record: Clone {
    /// How long changes to these records hold against fresh lists.
    const POLICY: Policy;
    fn key(&self) -> &str;
    /// Whether this copy reads as archived.
    fn archived(&self) -> bool;
    /// Show this record archived or not, ahead of the server. `server` is
    /// the server's own copy, which taking an archive back returns to.
    fn set_archived(&mut self, archived: bool, server: &Self);
}

/// How long, after the server accepted a change, fresh lists that still
/// disagree are overridden. `None` holds until a list agrees.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Policy {
    /// Against lists that lack a created record.
    pub created: Option<Duration>,
    /// Against lists that show the record the other way.
    pub archived: Option<Duration>,
}

/// One archive or restore write to send, from [`Overlay::archive`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Write {
    request: u64,
    pub archived: bool,
}

/// Every change to one server's records that it has not confirmed.
pub(crate) struct Overlay<R> {
    changes: Vec<Change<R>>,
    requests: u64,
}

struct Change<R> {
    key: String,
    /// The server's copy as last listed; for a record no list has had yet,
    /// the record as created.
    server: R,
    /// Created here and not listed yet: since when.
    created: Option<Instant>,
    archive: Option<Archive>,
}

struct Archive {
    archived: bool,
    /// The write in flight, or the last one sent.
    request: u64,
    /// When the server accepted the write; `None` while it is in flight.
    accepted: Option<Instant>,
    /// The latest fresh list agrees.
    agreed: bool,
}

impl<R> Default for Overlay<R> {
    fn default() -> Self {
        Self {
            changes: Vec::new(),
            requests: 0,
        }
    }
}

fn elapsed(since: Instant, window: Option<Duration>, now: Instant) -> bool {
    window.is_some_and(|window| now.duration_since(since) >= window)
}

impl<R: Record> Overlay<R> {
    fn position(&self, key: &str) -> Option<usize> {
        self.changes.iter().position(|change| change.key == key)
    }

    /// The change held for `record`, started from this copy if there is none.
    fn hold(&mut self, record: &R) -> usize {
        self.position(record.key()).unwrap_or_else(|| {
            self.changes.push(Change {
                key: record.key().to_owned(),
                server: record.clone(),
                created: None,
                archive: None,
            });
            self.changes.len() - 1
        })
    }

    /// A list from the server, which becomes what to show. A `fresh` list
    /// confirms what it agrees with and lets the server win where a window
    /// ran out; a saved one only gets the overlay. Every change still held
    /// is written into `list`. Returns whether a change ended.
    pub(crate) fn merge(&mut self, list: &mut Vec<R>, fresh: bool) -> bool {
        let mut ended = false;
        if fresh {
            let now = Instant::now();
            self.changes.retain_mut(|change| {
                let listed = list.iter().find(|record| record.key() == change.key);
                match listed {
                    Some(listed) => {
                        change.server = listed.clone();
                        ended |= change.created.take().is_some();
                    }
                    None if change
                        .created
                        .is_some_and(|since| elapsed(since, R::POLICY.created, now)) =>
                    {
                        change.created = None;
                        ended = true;
                    }
                    None => {}
                }
                if let Some(archive) = &mut change.archive {
                    // A record missing from a list may be archived, deleted,
                    // or only left out of a read that raced the write, so it
                    // counts once the write is accepted. One created here
                    // may simply not be listed yet.
                    archive.agreed = match listed {
                        Some(listed) => listed.archived() == archive.archived,
                        None => archive.accepted.is_some() && change.created.is_none(),
                    };
                    let settled = archive.accepted.is_some_and(|accepted| {
                        archive.agreed
                            || (listed.is_some() && elapsed(accepted, R::POLICY.archived, now))
                    });
                    if settled {
                        change.archive = None;
                        ended = true;
                    }
                }
                change.created.is_some() || change.archive.is_some()
            });
        }
        for change in &self.changes {
            let index = match list.iter().position(|record| record.key() == change.key) {
                Some(index) => index,
                None if change.created.is_some() => {
                    list.push(change.server.clone());
                    list.len() - 1
                }
                None => continue,
            };
            if let Some(archive) = &change.archive {
                list[index].set_archived(archive.archived, &change.server);
            }
        }
        ended
    }

    /// `record` was created here: show it in `shown`, and over every list,
    /// until a fresh list has it.
    pub(crate) fn create(&mut self, shown: &mut Vec<R>, record: R) {
        let index = self.hold(&record);
        let change = &mut self.changes[index];
        change.server = record.clone();
        change.created = Some(Instant::now());
        if !shown.iter().any(|copy| copy.key() == change.key) {
            shown.push(record);
        }
    }

    /// Stop holding the created records `gone` picks: the server said they
    /// are no longer this app's to show. The next list decides; archives
    /// stay held.
    pub(crate) fn drop_created(&mut self, gone: impl Fn(&R) -> bool) {
        self.changes.retain_mut(|change| {
            if gone(&change.server) {
                change.created = None;
            }
            change.created.is_some() || change.archive.is_some()
        });
    }

    /// Show `key` archived (or restored) in `shown` at once. Returns the
    /// write to send, or `None` when there is nothing to send: the record is
    /// not shown, already reads that way, or a write for it is in flight,
    /// which [`Self::settle`] then follows with this one.
    pub(crate) fn archive(&mut self, shown: &mut [R], key: &str, archived: bool) -> Option<Write> {
        let record = shown.iter_mut().find(|record| record.key() == key)?;
        if record.archived() == archived {
            return None;
        }
        self.requests = self.requests.wrapping_add(1);
        let request = self.requests;
        let index = self.hold(record);
        let change = &mut self.changes[index];
        record.set_archived(archived, &change.server);
        match &mut change.archive {
            Some(pending) => {
                pending.archived = archived;
                pending.agreed = false;
                // An accepted write has no writer left; start another.
                pending.accepted.take()?;
                pending.request = request;
            }
            None => {
                change.archive = Some(Archive {
                    archived,
                    request,
                    accepted: None,
                    agreed: false,
                })
            }
        }
        Some(Write { request, archived })
    }

    /// The server answered `write` for `key`. Returns the next write when
    /// what is wanted changed while it was in flight. A failure takes the
    /// change back in `shown`. An answer to a write that was taken back or
    /// replaced changes nothing.
    pub(crate) fn settle(
        &mut self,
        shown: &mut [R],
        key: &str,
        write: Write,
        succeeded: bool,
    ) -> Option<Write> {
        let index = self.position(key)?;
        let change = &mut self.changes[index];
        let archive = change
            .archive
            .as_mut()
            .filter(|archive| archive.request == write.request)?;
        if archive.archived != write.archived {
            if succeeded {
                let server = change.server.clone();
                change.server.set_archived(write.archived, &server);
            }
            archive.agreed = false;
            return Some(Write {
                request: write.request,
                archived: archive.archived,
            });
        }
        if succeeded {
            archive.accepted = Some(Instant::now());
            if !archive.agreed {
                return None;
            }
        } else if let Some(record) = shown.iter_mut().find(|record| record.key() == key) {
            record.set_archived(change.server.archived(), &change.server);
        }
        change.archive = None;
        if change.created.is_none() {
            self.changes.remove(index);
        }
        None
    }

    /// Another surface now owns whether `key` is archived: go back to the
    /// server's copy. The answer to a write in flight changes nothing.
    pub(crate) fn take_back_archive(&mut self, shown: &mut [R], key: &str) {
        let Some(index) = self.position(key) else {
            return;
        };
        let change = &mut self.changes[index];
        if change.archive.take().is_some()
            && let Some(record) = shown.iter_mut().find(|record| record.key() == key)
        {
            record.set_archived(change.server.archived(), &change.server);
        }
        if change.created.is_none() {
            self.changes.remove(index);
        }
    }

    /// Change `key`'s record in `shown` and in the copy held for it, so a
    /// list that still lacks a created record shows the change too.
    pub(crate) fn edit(&mut self, shown: &mut [R], key: &str, mut edit: impl FnMut(&mut R)) {
        if let Some(record) = shown.iter_mut().find(|record| record.key() == key) {
            edit(record);
        }
        if let Some(index) = self.position(key) {
            edit(&mut self.changes[index].server);
        }
    }

    /// The record created here that no fresh list has had yet.
    pub(crate) fn created(&self, key: &str) -> Option<&R> {
        self.changes
            .iter()
            .find(|change| change.key == key && change.created.is_some())
            .map(|change| &change.server)
    }

    /// Whether anything is held for `key`.
    #[cfg(test)]
    pub(crate) fn holds(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    pub(crate) fn clear(&mut self) {
        self.changes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record whose changes hold until a list agrees ([`Held`]), or
    /// whose accepted changes yield to the first fresh list that disagrees
    /// ([`Timed`]), or only its archives do ([`ArchiveTimed`]).
    #[derive(Clone, Debug, PartialEq)]
    struct Row<const P: u8> {
        id: &'static str,
        archived: bool,
        title: &'static str,
    }
    impl<const P: u8> Record for Row<P> {
        const POLICY: Policy = Policy {
            created: if P == 1 { Some(Duration::ZERO) } else { None },
            archived: if P == 0 { None } else { Some(Duration::ZERO) },
        };
        fn key(&self) -> &str {
            self.id
        }
        fn archived(&self) -> bool {
            self.archived
        }
        fn set_archived(&mut self, archived: bool, _: &Self) {
            self.archived = archived;
        }
    }
    type Held = Row<0>;
    type Timed = Row<1>;
    type ArchiveTimed = Row<2>;

    fn row<const P: u8>(id: &'static str) -> Row<P> {
        Row {
            id,
            archived: false,
            title: "",
        }
    }
    fn archived<const P: u8>(id: &'static str) -> Row<P> {
        Row {
            archived: true,
            ..row(id)
        }
    }
    /// What a list shows once merged.
    fn shown<const P: u8>(
        overlay: &mut Overlay<Row<P>>,
        mut list: Vec<Row<P>>,
        fresh: bool,
    ) -> Vec<Row<P>> {
        overlay.merge(&mut list, fresh);
        list
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// A fresh list read before the change landed.
        StaleFresh,
        /// A saved list from before the change.
        StaleSaved,
        /// The server accepts the write.
        Accept,
    }
    const STEPS: [Step; 3] = [Step::StaleFresh, Step::StaleSaved, Step::Accept];
    fn sequences(len: usize) -> Vec<Vec<Step>> {
        (0..len).fold(vec![vec![]], |all, _| {
            all.into_iter()
                .flat_map(|prefix| {
                    STEPS.iter().map(move |step| {
                        let mut next = prefix.clone();
                        next.push(*step);
                        next
                    })
                })
                .collect()
        })
    }

    /// The rule every surface relied on separately: no list that predates a
    /// change, fresh or saved, in any order with the server's answer, shows
    /// the change undone while it is held.
    #[test]
    fn a_list_from_before_a_change_never_undoes_it() {
        for steps in sequences(4) {
            let mut overlay = Overlay::<Held>::default();
            let mut list = vec![row("kept"), row("gone")];
            overlay.merge(&mut list, true);
            let write = overlay.archive(&mut list, "gone", true).unwrap();
            overlay.create(&mut list, row("new"));
            for step in &steps {
                match step {
                    Step::StaleFresh | Step::StaleSaved => {
                        let fresh = matches!(step, Step::StaleFresh);
                        list = shown(&mut overlay, vec![row("kept"), row("gone")], fresh);
                    }
                    Step::Accept => {
                        overlay.settle(&mut list, "gone", write, true);
                    }
                }
                let gone = list.iter().find(|row| row.id == "gone").unwrap();
                assert!(gone.archived, "{steps:?} restored the archived row");
                assert!(
                    list.iter().any(|row| row.id == "new"),
                    "{steps:?} dropped the created row"
                );
            }
        }
    }

    /// One row per way a created record ends: (policy, list, fresh, still
    /// shown after the list).
    #[test]
    fn created_records_hold_until_a_fresh_list_has_them() {
        // A held record: only presence ends it.
        let cases: [(&[&str], bool, bool); 3] = [
            (&[], true, true),
            (&[], false, true),
            (&["new"], false, true),
        ];
        for (ids, fresh, kept) in cases {
            let mut overlay = Overlay::<Held>::default();
            overlay.create(&mut vec![], row("new"));
            let list = ids.iter().map(|id| row(id)).collect();
            shown(&mut overlay, list, fresh);
            assert_eq!(overlay.created("new").is_some(), kept, "{ids:?} {fresh}");
        }
        // Presence in a fresh list confirms it: the server owns it from then
        // on, so a later list without it (deleted elsewhere) removes it.
        let mut overlay = Overlay::<Held>::default();
        overlay.create(&mut vec![], row("new"));
        assert!(shown(&mut overlay, vec![row("new")], true).len() == 1);
        assert!(overlay.created("new").is_none());
        assert!(shown(&mut overlay, vec![], true).is_empty());
        // A windowed record yields to a fresh list that still lacks it once
        // its window ran out, but never to a saved one.
        let mut overlay = Overlay::<Timed>::default();
        overlay.create(&mut vec![], row("new"));
        assert_eq!(shown(&mut overlay, vec![], false).len(), 1);
        assert!(shown(&mut overlay, vec![], true).is_empty());
    }

    /// The regression behind db89e1cb: a list sent before the create landed
    /// arrives after the reply and must not drop the new record, and the
    /// record is listed once when the server catches up.
    #[test]
    fn a_new_record_survives_lists_sent_before_it_and_is_listed_once() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("root")];
        overlay.merge(&mut list, true);
        overlay.create(&mut list, row("new"));
        let list = shown(&mut overlay, vec![row("root")], true);
        assert_eq!(
            list.iter().map(|row| row.id).collect::<Vec<_>>(),
            ["root", "new"]
        );
        let list = shown(&mut overlay, vec![row("new"), row("root")], true);
        assert_eq!(list.iter().filter(|row| row.id == "new").count(), 1);
    }

    /// One row per way an archive ends: (accepted, list after, still held).
    #[test]
    fn an_archive_holds_until_accepted_and_agreed_with() {
        let cases: [(bool, Option<bool>, bool); 6] = [
            // In flight, nothing a list says ends it.
            (false, Some(false), true),
            (false, Some(true), true),
            (false, None, true),
            // Accepted, a list that still shows it active does not either.
            (true, Some(false), true),
            // Accepted and listed archived, or no longer listed: confirmed.
            (true, Some(true), false),
            (true, None, false),
        ];
        for (accepted, listed, held) in cases {
            let mut overlay = Overlay::<Held>::default();
            let mut list = vec![row("a")];
            let write = overlay.archive(&mut list, "a", true).unwrap();
            if accepted {
                overlay.settle(&mut list, "a", write, true);
            }
            let list = listed.map_or(vec![], |archived| {
                vec![Row {
                    archived,
                    ..row("a")
                }]
            });
            let list = shown(&mut overlay, list, true);
            assert_eq!(overlay.holds("a"), held, "{accepted} {listed:?}");
            if let Some(row) = list.first() {
                assert_eq!(row.archived, held || listed == Some(true));
            }
        }
        // A list that merely lacked it before the answer does not confirm it:
        // the next read may have raced the write too.
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let write = overlay.archive(&mut list, "a", true).unwrap();
        let mut list = shown(&mut overlay, vec![], true);
        overlay.settle(&mut list, "a", write, true);
        assert!(shown(&mut overlay, vec![row("a")], true)[0].archived);
        // A list that agreed before the server answered confirms on the answer.
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let write = overlay.archive(&mut list, "a", true).unwrap();
        let mut list = shown(&mut overlay, vec![archived("a")], true);
        assert!(overlay.holds("a"));
        assert_eq!(overlay.settle(&mut list, "a", write, true), None);
        assert!(!overlay.holds("a"));
        // Once confirmed, another device restoring it is the server's call.
        assert!(!shown(&mut overlay, vec![row("a")], true)[0].archived);
    }

    /// An accepted archive that fresh lists keep contradicting: a held one
    /// waits, a windowed one yields once its window ran out. A saved list
    /// never makes it yield.
    #[test]
    fn an_accepted_archive_yields_to_disagreeing_lists_only_after_its_window() {
        let mut held = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let write = held.archive(&mut list, "a", true).unwrap();
        held.settle(&mut list, "a", write, true);
        assert!(shown(&mut held, vec![row("a")], true)[0].archived);
        let mut timed = Overlay::<Timed>::default();
        let mut list = vec![row("a")];
        let write = timed.archive(&mut list, "a", true).unwrap();
        timed.settle(&mut list, "a", write, true);
        assert!(shown(&mut timed, vec![row("a")], false)[0].archived);
        assert!(!shown(&mut timed, vec![row("a")], true)[0].archived);
        assert!(!timed.holds("a"));
    }

    #[test]
    fn a_failed_write_takes_back_only_the_archive() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a"), row("b")];
        let a = overlay.archive(&mut list, "a", true).unwrap();
        overlay.archive(&mut list, "b", true).unwrap();
        let renamed = Row {
            title: "Renamed",
            ..row("a")
        };
        let mut list = shown(&mut overlay, vec![renamed, row("b")], true);
        assert_eq!(overlay.settle(&mut list, "a", a, false), None);
        assert_eq!(
            list[0],
            Row {
                title: "Renamed",
                ..row("a")
            }
        );
        assert!(list[1].archived, "another record's archive stays");
        assert!(!overlay.holds("a"));
    }

    /// Archived on another device while our own write was failing: going
    /// back means back to what the server says now, not when it was clicked.
    #[test]
    fn a_failed_write_goes_back_to_the_latest_list() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let write = overlay.archive(&mut list, "a", true).unwrap();
        let mut list = shown(&mut overlay, vec![archived("a")], true);
        overlay.settle(&mut list, "a", write, false);
        assert!(list[0].archived);
    }

    /// Losing access ends created records, but must not let a stale list
    /// bring back an archived one once access returns.
    #[test]
    fn dropping_created_records_keeps_archives_held() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("gone")];
        let write = overlay.archive(&mut list, "gone", true).unwrap();
        overlay.create(&mut list, row("new"));
        overlay.drop_created(|_| true);
        overlay.settle(&mut list, "gone", write, true);
        assert_eq!(
            shown(&mut overlay, vec![row("gone")], true),
            [archived("gone")]
        );
    }

    /// A restore on another surface must not make a new chat vanish.
    #[test]
    fn taking_back_an_archive_keeps_a_created_record_held() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![];
        overlay.create(&mut list, row("new"));
        overlay.archive(&mut list, "new", true).unwrap();
        overlay.take_back_archive(&mut list, "new");
        assert_eq!(shown(&mut overlay, vec![], true), [row("new")]);
    }

    /// Rapid toggles share one writer: the answer to the first write hands
    /// back the latest wish, and a failed follow-up goes back to what the
    /// first write left on the server.
    #[test]
    fn toggles_in_flight_share_one_writer_and_roll_back_to_the_last_success() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let first = overlay.archive(&mut list, "a", true).unwrap();
        assert_eq!(overlay.archive(&mut list, "a", false), None);
        assert!(!list[0].archived);
        let next = overlay.settle(&mut list, "a", first, true).unwrap();
        assert!(!next.archived);
        assert_eq!(overlay.settle(&mut list, "a", next, false), None);
        assert!(list[0].archived, "the server holds the first write");
        // After acceptance a new wish starts its own writer, which waits for
        // a list of its own.
        let mut list = vec![row("b")];
        let archive = overlay.archive(&mut list, "b", true).unwrap();
        overlay.settle(&mut list, "b", archive, true);
        let restore = overlay.archive(&mut list, "b", false).unwrap();
        assert_ne!(archive, restore);
        overlay.settle(&mut list, "b", restore, true);
        assert!(!shown(&mut overlay, vec![archived("b")], true)[0].archived);
        assert!(overlay.holds("b"));
        shown(&mut overlay, vec![row("b")], true);
        assert!(!overlay.holds("b"));
    }

    /// A restore elsewhere takes the archive back; the old write's answer
    /// cannot undo a newer one.
    #[test]
    fn a_write_taken_back_cannot_roll_back_a_newer_one() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![row("a")];
        let old = overlay.archive(&mut list, "a", true).unwrap();
        overlay.take_back_archive(&mut list, "a");
        assert!(!list[0].archived);
        let new = overlay.archive(&mut list, "a", true).unwrap();
        assert_eq!(overlay.settle(&mut list, "a", old, false), None);
        assert!(list[0].archived);
        assert_eq!(overlay.settle(&mut list, "a", new, false), None);
        assert!(!list[0].archived);
    }

    /// cdb8fb22 for a record created here: archived before any list had
    /// it, it stays hidden while lists lack it (even past the archive's
    /// window) and does not come back when the create stops holding. A
    /// failed archive shows it again, still held as created.
    #[test]
    fn an_archived_new_record_never_comes_back_from_its_create() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![];
        overlay.create(&mut list, row("new"));
        let write = overlay.archive(&mut list, "new", true).unwrap();
        assert!(overlay.settle(&mut list, "new", write, false).is_none());
        assert!(!list[0].archived);
        assert!(!shown(&mut overlay, vec![], true)[0].archived);
        let mut timed = Overlay::<Timed>::default();
        let mut list = vec![];
        timed.create(&mut list, row("new"));
        let write = timed.archive(&mut list, "new", true).unwrap();
        timed.settle(&mut list, "new", write, true);
        // The create's window ran out in the same list: nothing shows it.
        assert!(shown(&mut timed, vec![], true).is_empty());
        assert!(!timed.holds("new"));
        // The archive's window is about lists that show the record; lists
        // that lack a record created here never make it yield.
        let mut held = Overlay::<ArchiveTimed>::default();
        let mut list = vec![];
        held.create(&mut list, row("new"));
        let write = held.archive(&mut list, "new", true).unwrap();
        held.settle(&mut list, "new", write, true);
        assert!(shown(&mut held, vec![], true)[0].archived);
        assert!(shown(&mut held, vec![], true)[0].archived);
        assert!(shown(&mut held, vec![archived("new")], true)[0].archived);
        assert!(!held.holds("new"));
    }

    /// An edit reaches a created record a later list still lacks.
    #[test]
    fn edits_reach_the_copy_held_for_a_new_record() {
        let mut overlay = Overlay::<Held>::default();
        let mut list = vec![];
        overlay.create(&mut list, row("new"));
        overlay.edit(&mut list, "new", |row| row.title = "Renamed");
        assert_eq!(shown(&mut overlay, vec![], true)[0].title, "Renamed");
        assert_eq!(overlay.created("new").unwrap().title, "Renamed");
    }
}
