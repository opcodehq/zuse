//! The unsent draft of every chat, by chat key ("" is the new-chat canvas).
//!
//! A draft is its saved text (the editor holds the text of the draft in
//! front), its staged files and captures, and the chip numbers its files go
//! by. A send takes the draft out as a [`DraftTake`]; a failed send hands it
//! back, merged by id with anything staged meanwhile. A queued message being
//! edited borrows the editor: the draft is set aside and comes back when the
//! edit ends.

use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};

use gpui::SharedString;
use zuse_protocol::attachment_mentions;

use crate::appshots::CapturedAppshot;
use crate::attachments::{self, StagedAttachment};
use crate::comments::ReviewComment;
use crate::context_items::ContextItem;

#[derive(Default)]
pub(crate) struct DraftStore {
    drafts: HashMap<String, Draft>,
    /// The file name each staged image arrived with, by attachment id: the
    /// upload is renamed `Image N`, but its chip and tile show the original.
    original_names: HashMap<String, SharedString>,
    /// Chip numbers that taken drafts still hold, so a file staged while one
    /// is out never gets the same number. Each lapses when its take is gone.
    out: Vec<Reserved>,
    /// The draft a queued message's edit displaced, with its key.
    set_aside: Option<(String, Draft)>,
}

/// What a draft holds now, for keeping it on disk.
pub(super) struct Held<'a> {
    pub(super) text: &'a str,
    pub(super) files: &'a [StagedAttachment],
    pub(super) captures: &'a [CapturedAppshot],
}

struct Reserved {
    key: String,
    highest: u32,
    take: Weak<()>,
}

#[derive(Default)]
struct Draft {
    /// Saved while the draft is not in the editor.
    text: String,
    files: Vec<StagedAttachment>,
    captures: Vec<CapturedAppshot>,
    /// The highest chip number handed out; numbers only grow within a draft,
    /// so a removed file never renumbers or retargets an earlier mention.
    next: u32,
    /// Chip numbers seen in the editor, for undo and deletion tracking.
    referenced: HashSet<u32>,
    /// Files whose last chip was removed. Undo that brings the chip back
    /// restages them from here.
    unstaged: Vec<StagedAttachment>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.files.is_empty()
            && self.captures.is_empty()
            && self.next == 0
            && self.referenced.is_empty()
            && self.unstaged.is_empty()
    }
}

/// What a new-chat draft takes along when the user picks another computer:
/// its text, files and captures. Each computer has its own composer and store.
#[derive(Default)]
pub(crate) struct CarriedDraft {
    pub(crate) text: String,
    files: Vec<StagedAttachment>,
    captures: Vec<CapturedAppshot>,
}

impl CarriedDraft {
    /// A draft read back from disk. Its files go by the names they were
    /// attached with; placing it numbers them again.
    pub(super) fn restored(
        text: String,
        files: Vec<StagedAttachment>,
        captures: Vec<CapturedAppshot>,
    ) -> Self {
        Self {
            text,
            files,
            captures,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty() && self.captures.is_empty()
    }
}

/// A draft out for a send. Dropping it settles the send; a failed send gives
/// it to [`DraftStore::hand_back`].
#[derive(Clone, Default)]
pub(crate) struct DraftTake {
    text: String,
    files: Vec<StagedAttachment>,
    captures: Vec<CapturedAppshot>,
    /// Review comments and context items, which live in `AppState`; the
    /// composer moves them in and out with the rest.
    pub(crate) comments: Vec<ReviewComment>,
    pub(crate) contexts: Vec<ContextItem>,
    /// The `issue-N.md` file [`Self::with_issue`] added, which the source
    /// picker adds again on the next send.
    issue: Option<String>,
    /// Its copy on disk, once it has one (see [`super::draft_disk`]).
    pub(super) kept: Option<super::draft_disk::KeptTake>,
    _hold: Option<Rc<()>>,
}

impl DraftTake {
    /// A message that was never a draft (one resent from history). Handing
    /// it back works like any other.
    pub(crate) fn detached(text: String, files: Vec<StagedAttachment>) -> Self {
        Self {
            text,
            files,
            ..Default::default()
        }
    }

    /// A message out of the prompt it was sent as: the context items ahead of
    /// its text and the review comments after it are themselves again. `source` names the message, so one handed
    /// back twice is staged once.
    pub(crate) fn from_prompt(prompt: &str, files: Vec<StagedAttachment>, source: &str) -> Self {
        let mut take = Self::detached(prompt.to_owned(), files);
        take.unfold(source);
        if let Some((text, comments)) = crate::comments::extract_comments(&take.text) {
            take.text = text;
            take.comments = comments;
        }
        take
    }

    /// Turn context items folded into the text back into items.
    pub(crate) fn unfold(&mut self, source: &str) {
        if let Some((text, contexts)) = crate::context_items::extract_contexts(&self.text) {
            self.text = text;
            for (ix, mut context) in contexts.into_iter().enumerate() {
                context.source_key = format!("sent-context:{source}:{ix}");
                self.contexts.push(context);
            }
        }
    }

    /// The prompt as sent: the context items, then the text.
    pub(crate) fn prompt(&self) -> String {
        crate::context_items::with_contexts(&self.text, &self.contexts)
    }

    /// Keep a sent message (it may be sent or returned later) without
    /// holding its chip numbers. Its draft leaves the disk, so call this once
    /// the message itself is safe across a restart.
    pub(crate) fn settled(mut self) -> Self {
        self._hold = None;
        self
    }

    /// Alive until the send settles.
    pub(super) fn hold(&self) -> Weak<()> {
        self._hold.as_ref().map(Rc::downgrade).unwrap_or_default()
    }

    /// Names everything besides the words.
    pub(super) fn item_ids(&self) -> impl Iterator<Item = &str> {
        let files = self.files.iter().map(|it| it.id.as_str());
        files
            .chain(self.captures.iter().map(|it| it.id.as_str()))
            .chain(self.comments.iter().map(|it| it.id.as_str()))
            .chain(self.contexts.iter().map(|it| it.id.as_str()))
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn files(&self) -> &[StagedAttachment] {
        &self.files
    }

    pub(crate) fn captures(&self) -> &[CapturedAppshot] {
        &self.captures
    }

    /// Add the issue a new chat starts from as `issue-N.md`. It never
    /// returns to the draft: the issue stays picked as the chat's source.
    pub(crate) fn with_issue(mut self, issue: Option<(u64, String)>) -> Self {
        if let Some((number, markdown)) = issue {
            let file =
                StagedAttachment::from_file(&format!("issue-{number}.md"), markdown.into_bytes());
            self.issue = Some(file.id.clone());
            self.files.push(file);
        }
        self
    }

    /// The same files in another form (scaled down for upload).
    pub(crate) fn replace_files(&mut self, files: Vec<StagedAttachment>) {
        self.files = files;
    }

    pub(crate) fn set_captures(&mut self, captures: Vec<CapturedAppshot>) {
        self.captures = captures;
    }

    pub(crate) fn remove_file(&mut self, id: &str) {
        self.files.retain(|file| file.id != id);
    }
}

/// Whether `draft` has `text` in lines of its own.
pub(super) fn says(draft: &str, text: &str) -> bool {
    let text = text.trim();
    text.is_empty()
        || draft.match_indices(text).any(|(at, _)| {
            let (before, after) = (&draft[..at], &draft[at + text.len()..]);
            (before.trim_end_matches(' ').is_empty() || before.ends_with('\n'))
                && (after.trim_end().is_empty() || after.starts_with('\n'))
        })
}
/// `text` ahead of `draft`; `None` when the draft says it already.
pub(super) fn joined(text: &str, draft: &str) -> Option<String> {
    if says(draft, text) {
        None
    } else if draft.trim().is_empty() {
        Some(text.to_owned())
    } else {
        Some(format!("{text}\n\n{draft}"))
    }
}

impl DraftStore {
    pub(crate) fn text(&self, key: &str) -> &str {
        self.drafts.get(key).map_or("", |draft| draft.text.as_str())
    }

    /// Save the text of a draft leaving the editor; empty clears it.
    pub(crate) fn save_text(&mut self, key: &str, text: String) {
        if text.is_empty() && !self.drafts.contains_key(key) {
            return;
        }
        self.draft(key).text = text;
        self.prune(key);
    }

    /// Navigation: save the text leaving the editor under `from` and return
    /// the text `to` saved.
    pub(crate) fn swap(&mut self, from: &str, from_text: String, to: &str) -> String {
        self.save_text(from, from_text);
        self.text(to).to_owned()
    }

    pub(crate) fn files(&self, key: &str) -> &[StagedAttachment] {
        self.drafts
            .get(key)
            .map_or(&[], |draft| draft.files.as_slice())
    }

    pub(crate) fn captures(&self, key: &str) -> &[CapturedAppshot] {
        self.drafts
            .get(key)
            .map_or(&[], |draft| draft.captures.as_slice())
    }

    /// Whether `key` keeps saved text, files or captures.
    pub(crate) fn holds(&self, key: &str) -> bool {
        self.drafts.get(key).is_some_and(|draft| {
            !draft.text.is_empty() || !draft.files.is_empty() || !draft.captures.is_empty()
        })
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
        self.drafts.keys().map(String::as_str)
    }

    /// `key`'s own draft: the one set aside while a queued message's edit has
    /// the editor, otherwise the one here with `live`, the editor's text when
    /// it is in front.
    pub(super) fn held<'a>(&'a self, key: &str, live: Option<&'a str>) -> Option<Held<'a>> {
        let aside = self.set_aside.iter().find(|(aside, _)| aside == key);
        let (draft, live) = match aside {
            Some((_, draft)) => (Some(draft), None),
            None => (self.drafts.get(key), live),
        };
        let text = live.unwrap_or_else(|| draft.map_or("", |draft| draft.text.as_str()));
        let files = draft.map_or(&[][..], |draft| &draft.files);
        let captures = draft.map_or(&[][..], |draft| &draft.captures);
        (!text.trim().is_empty() || !files.is_empty() || !captures.is_empty()).then_some(Held {
            text,
            files,
            captures,
        })
    }

    pub(crate) fn original_name(&self, id: &str) -> Option<&SharedString> {
        self.original_names.get(id)
    }

    /// Stage files on `key`. With the editor's `text` (the draft is in
    /// front) each gets the next chip number: above anything the draft holds
    /// or `text` mentions, and anything a taken draft still holds; images are
    /// renamed `Image N`. A draft not in front gets them as plain tiles.
    pub(crate) fn stage(&mut self, key: &str, files: Vec<StagedAttachment>, text: Option<&str>) {
        let Some(text) = text else {
            self.draft(key).files.extend(files);
            return;
        };
        let mentioned = attachment_mentions::attachment_mention_indices(text)
            .into_iter()
            .max()
            .unwrap_or(0);
        let reserved = self.reserved(key);
        let draft = self.drafts.entry(key.to_owned()).or_default();
        for mut file in files {
            let held = draft.files.iter().filter_map(|f| f.mention).max();
            draft.next = draft
                .next
                .max(held.unwrap_or(0))
                .max(mentioned)
                .max(reserved)
                + 1;
            label(&mut self.original_names, &mut file, draft.next);
            draft.files.push(file);
        }
    }

    /// Every draft's files, the set-aside draft's included.
    pub(crate) fn all_files(&self) -> impl Iterator<Item = &StagedAttachment> {
        self.drafts
            .values()
            .chain(self.set_aside.iter().map(|(_, draft)| draft))
            .flat_map(|draft| &draft.files)
    }

    /// Make `files` all that `key` stages, exactly as given.
    pub(crate) fn replace_files(&mut self, key: &str, files: Vec<StagedAttachment>) {
        self.draft(key).files = files;
        self.prune(key);
    }

    /// Put files on `key` exactly as given.
    #[cfg(any(test, feature = "browser-fixture"))]
    pub(crate) fn insert_files(&mut self, key: &str, files: Vec<StagedAttachment>) {
        self.draft(key).files.extend(files);
    }

    #[cfg(test)]
    pub(crate) fn insert_captures(&mut self, key: &str, captures: Vec<CapturedAppshot>) {
        self.draft(key).captures.extend(captures);
    }

    /// No draft keeps a file or a capture.
    #[cfg(test)]
    pub(crate) fn stages_nothing(&self) -> bool {
        self.drafts
            .values()
            .all(|draft| draft.files.is_empty() && draft.captures.is_empty())
    }

    /// Add a capture to `key`; `behind_edit` puts it in the draft a queued
    /// message's edit set aside on `key`, when there is one.
    pub(crate) fn add_capture(&mut self, key: &str, capture: CapturedAppshot, behind_edit: bool) {
        if behind_edit && let Some((aside, draft)) = &mut self.set_aside {
            if aside == key {
                draft.captures.push(capture);
                return;
            }
        }
        self.draft(key).captures.push(capture);
    }

    /// The bytes of `key`'s captures, the set-aside draft's included.
    pub(crate) fn capture_bytes(&self, key: &str) -> u64 {
        let aside = self
            .set_aside
            .iter()
            .filter(|(aside, _)| aside == key)
            .flat_map(|(_, draft)| &draft.captures);
        self.captures(key)
            .iter()
            .chain(aside)
            .map(|capture| capture.screenshot.bytes().len() as u64)
            .sum()
    }

    /// Remove a staged file. A file with a chip is kept for undo; its chip
    /// number is returned so its chips can go too.
    pub(crate) fn remove_file(&mut self, key: &str, id: &str) -> Option<u32> {
        let draft = self.drafts.get_mut(key)?;
        let at = draft.files.iter().position(|file| file.id == id)?;
        let removed = draft.files.remove(at);
        let mention = removed.mention;
        if mention.is_some() {
            draft.unstaged.push(removed);
        }
        self.prune(key);
        mention
    }

    pub(crate) fn remove_capture(&mut self, key: &str, id: &str) {
        if let Some(draft) = self.drafts.get_mut(key) {
            draft.captures.retain(|capture| capture.id != id);
            self.prune(key);
        }
    }

    pub(crate) fn retain_files(&mut self, key: &str, keep: impl FnMut(&StagedAttachment) -> bool) {
        if let Some(draft) = self.drafts.get_mut(key) {
            draft.files.retain(keep);
            self.prune(key);
        }
    }

    /// Keep staged files and their chips in step with the chip numbers
    /// `mentioned` in the editor: a file whose last chip is gone leaves the
    /// draft (kept for undo), and one whose chip came back returns. Files the
    /// prompt never mentioned are left alone. True when the files changed.
    pub(crate) fn reconcile(&mut self, key: &str, mentioned: &[u32]) -> bool {
        let draft = self.drafts.entry(key.to_owned()).or_default();
        draft.referenced.extend(mentioned.iter().copied());
        let referenced = &draft.referenced;
        let (restored, mut stash): (Vec<_>, Vec<_>) = std::mem::take(&mut draft.unstaged)
            .into_iter()
            .partition(|file| file.mention.is_some_and(|index| mentioned.contains(&index)));
        let (mut kept, dropped): (Vec<_>, Vec<_>) = std::mem::take(&mut draft.files)
            .into_iter()
            .partition(|file| {
                file.mention
                    .is_none_or(|index| !referenced.contains(&index) || mentioned.contains(&index))
            });
        let changed = !restored.is_empty() || !dropped.is_empty();
        kept.extend(restored);
        kept.sort_by_key(|file| file.mention.unwrap_or(0));
        stash.extend(dropped);
        draft.unstaged = stash;
        draft.files = kept;
        self.prune(key);
        changed
    }

    /// Whether the file with chip number `index` goes along when `key`'s draft
    /// moves to another computer. A checkpoint only starts a cloud chat.
    pub(crate) fn carries_file(&self, key: &str, index: u32) -> bool {
        self.files(key)
            .iter()
            .any(|file| file.mention == Some(index) && !file.workspace_handoff)
    }

    /// Take a returned message out of `key`'s own draft again: the files and
    /// captures in `items`, and its words, which leaves `text`.
    pub(super) fn withdraw(&mut self, key: &str, items: &HashSet<String>, text: String) {
        self.on_own_draft(key, |store| {
            let draft = store.draft(key);
            draft.files.retain(|file| !items.contains(&file.id));
            draft.captures.retain(|it| !items.contains(&it.id));
            draft.text = text;
            store.prune(key);
        });
    }

    /// Take the files and captures of `key` along with `text` (which holds
    /// the chips of those files) to another computer's composer. Undo that
    /// brings a chip back here restages its file.
    pub(crate) fn carry_out(&mut self, key: &str, text: String) -> CarriedDraft {
        let Some(draft) = self.drafts.get_mut(key) else {
            return CarriedDraft {
                text,
                ..Default::default()
            };
        };
        let (kept, mut files): (Vec<_>, Vec<_>) = std::mem::take(&mut draft.files)
            .into_iter()
            .partition(|file| file.workspace_handoff);
        draft.files = kept;
        draft
            .unstaged
            .extend(files.iter().filter(|file| file.mention.is_some()).cloned());
        let captures = std::mem::take(&mut draft.captures);
        for file in &mut files {
            // `Image N` is this draft's number; the next one labels it again.
            if let Some(name) = self.original_names.get(&file.id) {
                file.name = name.to_string();
            }
        }
        self.prune(key);
        CarriedDraft {
            text,
            files,
            captures,
        }
    }

    /// Stage a carried draft on `key`, whose editor holds `live_text`. Its
    /// files are numbered after the ones already here; returns its text with
    /// the chips renumbered to match.
    pub(crate) fn carry_in(&mut self, key: &str, carried: CarriedDraft, live_text: &str) -> String {
        let CarriedDraft {
            mut text,
            files,
            captures,
        } = carried;
        let numbers: Vec<(String, u32)> = files
            .iter()
            .filter_map(|file| Some((file.id.clone(), file.mention?)))
            .collect();
        if !files.is_empty() {
            self.stage(key, files, Some(live_text));
        }
        if !captures.is_empty() {
            self.draft(key).captures.extend(captures);
        }
        for chip in attachment_mentions::attachment_mentions(&text)
            .into_iter()
            .rev()
        {
            let index = numbers
                .iter()
                .find(|(_, old)| *old == chip.index)
                .and_then(|(id, _)| self.files(key).iter().find(|file| file.id == *id))
                .and_then(|file| file.mention);
            if let Some(index) = index {
                let name = (!chip.is_image).then_some(chip.label.as_str());
                let link = attachment_mentions::attachment_mention_link(index, name);
                text.replace_range(chip.range, &link);
            }
        }
        text
    }

    /// The canvas draft got its own key.
    pub(crate) fn rekey(&mut self, from: &str, to: &str) {
        if let Some(draft) = self.drafts.remove(from) {
            self.drafts.insert(to.to_owned(), draft);
        }
        for reserved in &mut self.out {
            if reserved.key == from {
                reserved.key = to.to_owned();
            }
        }
        if let Some((aside, _)) = &mut self.set_aside
            && aside == from
        {
            *aside = to.to_owned();
        }
    }

    /// Drop everything kept for `key` (a deleted chat, a closed tab).
    pub(crate) fn discard(&mut self, key: &str) {
        if let Some(draft) = self.drafts.remove(key) {
            for file in draft.files.iter().chain(&draft.unstaged) {
                self.original_names.remove(&file.id);
            }
        }
        self.out.retain(|reserved| reserved.key != key);
        if self
            .set_aside
            .as_ref()
            .is_some_and(|(aside, _)| aside == key)
        {
            self.set_aside = None;
        }
    }

    /// Take `key`'s draft for a send: `text` (what the editor held), its
    /// files and captures. The draft starts over; until the take is dropped
    /// or handed back, files staged on `key` number above its files.
    pub(crate) fn take(&mut self, key: &str, text: String) -> DraftTake {
        let draft = self.drafts.remove(key).unwrap_or_default();
        let hold = Rc::new(());
        if let Some(highest) = draft.files.iter().filter_map(|file| file.mention).max() {
            self.out.push(Reserved {
                key: key.to_owned(),
                highest,
                take: Rc::downgrade(&hold),
            });
        }
        DraftTake {
            text,
            files: draft.files,
            captures: draft.captures,
            _hold: Some(hold),
            ..Default::default()
        }
    }

    /// A send failed: its files and captures return to `to`, first, followed
    /// by those staged on `drain` and `to` since (merged by id). Anything
    /// staged meanwhile whose chip number the take holds is renumbered above
    /// them. Returns the taken text for the caller to place. While a queued
    /// message's edit has the editor, they join the draft it set aside.
    pub(crate) fn hand_back(&mut self, take: DraftTake, to: &str, drain: &[&str]) -> String {
        self.on_own_draft(to, |store| store.hand_back_here(take, to, drain))
    }

    /// A message that was not taken from `key`'s draft is about to be handed
    /// back to it: stage its files there now, numbered after the ones that
    /// `live_text` may mention. Returns the rest, its chips renumbered.
    pub(crate) fn number_after(
        &mut self,
        key: &str,
        mut take: DraftTake,
        live_text: &str,
    ) -> DraftTake {
        let carried = CarriedDraft {
            text: std::mem::take(&mut take.text),
            files: std::mem::take(&mut take.files),
            captures: std::mem::take(&mut take.captures),
        };
        take.text = self.on_own_draft(key, |store| {
            let mut carried = carried;
            attachments::pair_with_chips(&carried.text, &mut carried.files);
            store.carry_in(key, carried, live_text)
        });
        take
    }

    /// Run `change` on `key`'s own draft, also while a queued message's edit
    /// has set it aside.
    fn on_own_draft<T>(&mut self, key: &str, change: impl FnOnce(&mut Self) -> T) -> T {
        let edit = self
            .set_aside
            .take_if(|(aside, _)| aside == key)
            .map(|(_, draft)| self.drafts.insert(key.to_owned(), draft));
        let result = change(self);
        if let Some(edit) = edit {
            let draft = self.drafts.remove(key).unwrap_or_default();
            self.set_aside = Some((key.to_owned(), draft));
            if let Some(edit) = edit {
                self.drafts.insert(key.to_owned(), edit);
            }
        }
        result
    }

    /// Put `text` ahead of what `key`'s saved draft says, unless it says it
    /// already.
    pub(super) fn join_text(&mut self, key: &str, text: &str) {
        let draft = match &mut self.set_aside {
            Some((aside, draft)) if aside == key => draft,
            _ => self.draft(key),
        };
        if let Some(joined) = joined(text, &draft.text) {
            draft.text = joined;
        }
        self.prune(key);
    }

    fn hand_back_here(&mut self, take: DraftTake, to: &str, drain: &[&str]) -> String {
        let DraftTake {
            text,
            mut files,
            mut captures,
            issue,
            ..
        } = take;
        files.retain(|file| issue.as_ref() != Some(&file.id));
        let taken = files.len();
        for key in drain.iter().copied().chain([to]) {
            let Some(draft) = self.drafts.get_mut(key) else {
                continue;
            };
            for file in draft.files.drain(..) {
                if !files.iter().any(|held| held.id == file.id) {
                    files.push(file);
                }
            }
            for capture in draft.captures.drain(..) {
                if !captures.iter().any(|held| held.id == capture.id) {
                    captures.push(capture);
                }
            }
            // The drained draft was the failed send's chat; nothing of it stays.
            if key != to && draft.text.is_empty() {
                self.drafts.remove(key);
            }
        }
        let mut highest = files.iter().filter_map(|file| file.mention).max();
        let held: HashSet<u32> = files[..taken].iter().filter_map(|f| f.mention).collect();
        for file in &mut files[taken..] {
            if file.mention.is_some_and(|index| held.contains(&index)) {
                let index = highest.unwrap_or(0) + 1;
                highest = Some(index);
                label(&mut self.original_names, file, index);
            }
        }
        let draft = self.draft(to);
        draft.files = files;
        draft.captures = captures;
        draft.next = draft.next.max(highest.unwrap_or(0));
        self.prune(to);
        text
    }

    /// A queued message borrows the editor on `key`: the draft (with
    /// `live_text`, what the editor held) is set aside, and the message's
    /// files and captures take its place, its files numbered by the chips in
    /// `queued_text` that name them.
    pub(crate) fn borrow_editor(
        &mut self,
        key: &str,
        live_text: String,
        queued_text: &str,
        mut files: Vec<StagedAttachment>,
        captures: Vec<CapturedAppshot>,
    ) {
        let mut draft = self.drafts.remove(key).unwrap_or_default();
        // A second borrow keeps the draft the first one set aside.
        if self
            .set_aside
            .as_ref()
            .is_none_or(|(aside, _)| aside != key)
        {
            draft.text = live_text;
            self.set_aside = Some((key.to_owned(), draft));
        }
        attachments::pair_with_chips(queued_text, &mut files);
        self.drafts.insert(
            key.to_owned(),
            Draft {
                files,
                captures,
                ..Default::default()
            },
        );
        self.prune(key);
    }

    /// Whether a queued message's edit has set a draft aside.
    pub(crate) fn editor_borrowed(&self) -> bool {
        self.set_aside.is_some()
    }

    /// The edit ended: the set-aside draft comes back whole and the edit's
    /// files go. Returns its text for the editor when `key` is in front.
    pub(crate) fn return_editor(&mut self, key: &str) -> Option<String> {
        let (aside, mut draft) = self.set_aside.take()?;
        let text = std::mem::take(&mut draft.text);
        if aside != key {
            draft.text = text;
            self.drafts.insert(aside.clone(), draft);
            self.prune(&aside);
            return None;
        }
        self.drafts.insert(aside, draft);
        self.prune(key);
        Some(text)
    }

    /// The queued message was removed elsewhere mid-edit: keep both. The
    /// set-aside draft returns with the edit's files and captures after its
    /// own; the edit's chips would collide with the draft's, so its files
    /// become plain tiles and its chips their labels. Returns the joined text.
    pub(crate) fn merge_borrowed(&mut self, key: &str, edited_text: &str) -> Option<String> {
        if self
            .set_aside
            .as_ref()
            .is_none_or(|(aside, _)| aside != key)
        {
            return None;
        }
        let (_, mut draft) = self.set_aside.take()?;
        let edit = self.drafts.remove(key).unwrap_or_default();
        draft.captures.extend(edit.captures);
        draft
            .files
            .extend(edit.files.into_iter().map(|file| StagedAttachment {
                mention: None,
                ..file
            }));
        let edited = attachment_mentions::attachment_mention_prompt(edited_text);
        let text = [std::mem::take(&mut draft.text), edited]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        self.drafts.insert(key.to_owned(), draft);
        self.prune(key);
        Some(text)
    }

    fn draft(&mut self, key: &str) -> &mut Draft {
        self.drafts.entry(key.to_owned()).or_default()
    }

    fn prune(&mut self, key: &str) {
        if self.drafts.get(key).is_some_and(Draft::is_empty) {
            self.drafts.remove(key);
        }
    }

    fn reserved(&mut self, key: &str) -> u32 {
        self.out.retain(|reserved| reserved.take.strong_count() > 0);
        self.out
            .iter()
            .filter(|reserved| reserved.key == key)
            .map(|reserved| reserved.highest)
            .max()
            .unwrap_or(0)
    }
}

/// Give `file` chip number `index`; an image is renamed `Image N`, keeping
/// the name it arrived with for its chip and tile.
fn label(names: &mut HashMap<String, SharedString>, file: &mut StagedAttachment, index: u32) {
    if let Some(image) = file.image() {
        let format = image.format;
        names
            .entry(file.id.clone())
            .or_insert_with(|| SharedString::from(file.name.clone()));
        file.name = attachments::ensure_extension(&attachment_mentions::image_label(index), format);
    }
    file.mention = Some(index);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_carried_draft_renumbers_its_chips_after_the_files_already_there() {
        let link = attachment_mentions::attachment_mention_link;
        let (mut from, mut to) = (DraftStore::default(), DraftStore::default());
        let notes = StagedAttachment::from_file("notes.md", b"notes".to_vec());
        let mut checkpoint = StagedAttachment::from_file("checkpoint.md", b"c".to_vec());
        checkpoint.workspace_handoff = true;
        from.stage("", vec![png(), notes, checkpoint], Some(""));
        to.stage("canvas", vec![png()], Some(""));
        let original = from.original_name(&from.files("")[0].id).cloned();

        assert!(from.carries_file("", 2) && !from.carries_file("", 3));
        let text = format!("{} and {}", link(1, None), link(2, Some("notes.md")));
        let carried = from.carry_out("", text);
        assert_eq!(from.files("").len(), 1, "the checkpoint stays");
        let text = to.carry_in("canvas", carried, "");

        assert_eq!(
            text,
            format!("{} and {}", link(2, None), link(3, Some("notes.md")))
        );
        let files = to.files("canvas");
        let names: Vec<_> = files.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["Image 1.png", "Image 2.png", "notes.md"]);
        assert_eq!(to.original_name(&files[1].id).cloned(), original);
        // Undo on the source brings the chip and its file back.
        assert!(from.reconcile("", &[1]));
        assert!(from.files("").iter().any(|file| file.mention == Some(1)));
    }

    #[test]
    fn returned_files_of_the_same_name_keep_their_own_chips() {
        let link = |index| attachment_mentions::attachment_mention_link(index, Some("notes.md"));
        let mut store = DraftStore::default();
        store.stage("chat", vec![file("own.txt")], Some(""));
        let files = vec![file("notes.md"), file("notes.md")];
        let ids: Vec<_> = files.iter().map(|file| file.id.clone()).collect();
        let sent = format!("{} then {}", link(1), link(2));
        let take = store.number_after("chat", DraftTake::detached(sent, files), "");
        assert_eq!(take.text(), format!("{} then {}", link(2), link(3)));
        let numbered = store.files("chat").iter().skip(1);
        let numbered: Vec<_> = numbered.map(|it| (it.id.clone(), it.mention)).collect();
        assert_eq!(
            numbered,
            [(ids[0].clone(), Some(2)), (ids[1].clone(), Some(3))]
        );
    }

    fn png() -> StagedAttachment {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(1, 1)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        attachments::stage_clipboard_image(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            bytes.into_inner(),
        ))
    }

    fn file(name: &str) -> StagedAttachment {
        StagedAttachment::from_file(name, name.as_bytes().to_vec())
    }

    fn numbered(files: &[StagedAttachment]) -> Vec<(String, Option<u32>)> {
        files
            .iter()
            .map(|file| (file.name.clone(), file.mention))
            .collect()
    }

    #[test]
    fn a_file_staged_during_a_failed_send_keeps_its_own_chip_number() {
        let mut store = DraftStore::default();
        store.stage("chat", vec![png(), file("notes.txt")], Some(""));
        let take = store.take("chat", "Look at [Image 1](attachment:1)".into());
        assert!(store.files("chat").is_empty(), "the strip empties on send");

        store.stage("chat", vec![file("later.txt")], Some(""));
        assert_eq!(
            store.files("chat")[0].mention,
            Some(3),
            "a chip for it typed during the send must not name a taken file"
        );
        let text = store.hand_back(take, "chat", &[]);

        assert_eq!(text, "Look at [Image 1](attachment:1)");
        assert_eq!(
            numbered(store.files("chat")),
            vec![
                ("Image 1.png".into(), Some(1)),
                ("notes.txt".into(), Some(2)),
                ("later.txt".into(), Some(3)),
            ]
        );
    }

    #[test]
    fn a_new_chat_hand_back_drains_the_minted_chat_and_renumbers_its_clashes() {
        let mut store = DraftStore::default();
        store.stage("", vec![file("a.txt")], Some(""));
        let first = store.files("")[0].id.clone();
        let take = store.take("", "First message".into());
        // The composer moved to the minted chat, where numbering is its own.
        store.stage("minted", vec![file("b.txt")], Some(""));

        let text = store.hand_back(take, "", &["minted"]);

        assert_eq!(text, "First message");
        assert_eq!(
            numbered(store.files("")),
            vec![("a.txt".into(), Some(1)), ("b.txt".into(), Some(2))]
        );
        assert_eq!(store.files("")[0].id, first);
        assert!(store.files("minted").is_empty());
        assert!(!store.keys().any(|key| key == "minted"));
    }

    #[test]
    fn a_hand_back_merges_captures_by_id_and_keeps_the_sent_ones_first() {
        let mut store = DraftStore::default();
        let original = crate::appshots::tests::shot();
        let mut fresh = original.clone();
        fresh.id = "fresh".into();
        store.add_capture("", original.clone(), false);
        let take = store.take("", String::new());
        store.add_capture("minted", original.clone(), false);
        store.add_capture("", fresh, false);

        store.hand_back(take, "", &["minted"]);

        let ids: Vec<_> = store.captures("").iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, [original.id.as_str(), "fresh"]);
        assert!(store.captures("minted").is_empty());
    }

    #[test]
    fn a_failed_new_chat_hands_back_its_files_but_not_its_issue() {
        let mut store = DraftStore::default();
        store.stage("", vec![file("a.txt")], Some(""));
        let take = store
            .take("", "Fix it".into())
            .with_issue(Some((7, "# Crash on start".into())));
        assert_eq!(take.files().len(), 2, "the issue goes out with the send");

        store.hand_back(take, "", &[]);

        // The issue is still the picked source; the next send attaches it
        // again, so a returned copy would send it twice.
        assert_eq!(numbered(store.files("")), vec![("a.txt".into(), Some(1))]);
    }

    #[test]
    fn handing_back_twice_never_duplicates_a_file() {
        let mut store = DraftStore::default();
        store.stage("chat", vec![file("a.txt")], Some(""));
        let take = store.take("chat", String::new());
        store.hand_back(take.clone(), "chat", &[]);
        store.hand_back(take, "chat", &[]);
        assert_eq!(store.files("chat").len(), 1);
    }

    #[test]
    fn switching_chats_keeps_the_new_chat_draft() {
        let mut store = DraftStore::default();
        store.stage("", vec![file("plan.md")], Some("Plan the release"));
        let loaded = store.swap("", "Plan the release".into(), "chat");
        assert_eq!(loaded, "");
        store.save_text("chat", "Reply in the chat".into());

        let loaded = store.swap("chat", String::new(), "");

        assert_eq!(loaded, "Plan the release");
        assert_eq!(store.files("")[0].name, "plan.md");
        assert!(!store.holds("chat"), "an emptied chat draft is dropped");
    }

    #[test]
    fn a_queue_edit_borrow_survives_the_row_being_removed_remotely() {
        let mut store = DraftStore::default();
        store.stage("chat", vec![png()], Some(""));
        let queued = format!(
            "Queued {}",
            attachment_mentions::attachment_mention_link(1, Some("queued.txt"))
        );
        store.borrow_editor(
            "chat",
            "My draft".into(),
            &queued,
            vec![file("queued.txt")],
            Vec::new(),
        );
        assert_eq!(
            store.files("chat")[0].mention,
            Some(1),
            "the edit's chips stay live"
        );
        assert!(store.editor_borrowed());

        let text = store.merge_borrowed("chat", &queued).unwrap();

        assert_eq!(text, "My draft\n\nQueued queued.txt");
        assert_eq!(
            numbered(store.files("chat")),
            vec![("Image 1.png".into(), Some(1)), ("queued.txt".into(), None)]
        );
        assert!(!store.editor_borrowed());
        assert_eq!(
            store.return_editor("chat"),
            None,
            "nothing is set aside twice"
        );
    }

    #[test]
    fn leaving_a_queue_edit_restores_the_draft_and_its_numbering() {
        let mut store = DraftStore::default();
        store.stage("chat", vec![file("a.txt"), file("b.txt")], Some(""));
        store.remove_file("chat", &store.files("chat")[1].id.clone());
        store.borrow_editor("chat", "Draft".into(), "", vec![file("q.txt")], Vec::new());
        store.stage("chat", vec![file("edit.txt")], Some(""));

        assert_eq!(store.return_editor("chat").as_deref(), Some("Draft"));
        store.stage("chat", vec![file("c.txt")], Some("Draft"));

        assert_eq!(
            numbered(store.files("chat")),
            vec![("a.txt".into(), Some(1)), ("c.txt".into(), Some(3))],
            "the edit's files go and a removed number is never reused"
        );
    }

    #[test]
    fn a_capture_during_a_queue_edit_save_joins_the_set_aside_draft() {
        let mut store = DraftStore::default();
        store.borrow_editor("chat", "Draft".into(), "", Vec::new(), Vec::new());
        let mut capture = crate::appshots::tests::shot();
        capture.id = "late".into();
        capture.screenshot = file("0123456789");
        store.add_capture("chat", capture, true);
        assert!(
            store.captures("chat").is_empty(),
            "the saved edit is unchanged"
        );
        assert_eq!(
            store.capture_bytes("chat"),
            10,
            "it counts toward the limit"
        );
        store.return_editor("chat");
        assert_eq!(store.captures("chat")[0].id, "late");
    }

    #[test]
    fn removing_a_chipped_file_keeps_it_for_undo_until_its_chip_returns() {
        let mut store = DraftStore::default();
        store.stage("chat", vec![file("a.txt")], Some(""));
        assert!(!store.reconcile("chat", &[1]));
        assert!(store.reconcile("chat", &[]), "its last chip was deleted");
        assert!(store.files("chat").is_empty());
        assert!(store.reconcile("chat", &[1]), "undo brought the chip back");
        assert_eq!(
            numbered(store.files("chat")),
            vec![("a.txt".into(), Some(1))]
        );
    }

    /// A refused or cancelled message is a draft as it was written: its
    /// review comments are comments again, never text in the editor.
    #[test]
    fn a_returned_message_has_its_notes_and_review_comments_apart_from_its_words() {
        use crate::comments::{CommentSide, ReviewComment, with_comments};
        let comments = [
            ReviewComment::file("src/main.rs", 7, "rename this\n\nand: that"),
            ReviewComment::new("src/lib.rs", CommentSide::Old, 3, "why (L): gone?"),
            ReviewComment::new("src/lib.rs", CommentSide::New, 4, "- a list\n- of two"),
        ];
        let seen = |comments: &[ReviewComment]| -> Vec<_> {
            comments
                .iter()
                .map(|c| (c.location(), c.side(), c.body.clone()))
                .collect()
        };
        for words in ["look at my notes", ""] {
            let note = crate::context_items::chat_annotation("chat", "Quoted", "is this right?");
            let prompt =
                crate::context_items::with_contexts(&with_comments(words, &comments), &[note]);
            let take = DraftTake::from_prompt(&prompt, Vec::new(), "m1");
            assert_eq!(take.text(), words);
            assert_eq!(take.contexts.len(), 1);
            assert_eq!(seen(&take.comments), seen(&comments));
        }
    }
}
