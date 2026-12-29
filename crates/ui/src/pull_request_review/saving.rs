//! Text on its way to the engine. Every field saves itself as it is typed,
//! one request at a time and in order, and shows what the engine has once it
//! holds nothing of its own.
use super::*;

/// Typing is saved this long after it pauses, or sooner when it is sent.
const SAVE_AFTER: Duration = Duration::from_millis(300);
const SAVE_AGAIN: Duration = Duration::from_secs(3);
pub(super) const LOOK_AGAIN: Duration = Duration::from_millis(30);

/// What the summary's text is saved as; comments have ids of their own.
pub(super) const SUMMARY: &str = "";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Lines(PickedLines),
    /// These lines are gone already, so only the text is kept.
    Gone(PickedLines),
    Reply(String),
    /// It exists already; only its text changes.
    Kept,
}

impl Place {
    /// Where a comment is written again after the engine let go of it.
    pub(super) fn of(draft: &ReviewDraft) -> Self {
        match &draft.place {
            DraftPlace::Reply { thread_id } => Self::Reply(thread_id.clone()),
            DraftPlace::Lines(lines) => {
                let picked = PickedLines {
                    path: lines.path.clone(),
                    side: lines.side,
                    start: lines.start_line,
                    line: lines.line,
                    head: lines.head_ref_oid.clone(),
                    base: lines.base_ref_oid.clone(),
                };
                if draft.misplaced {
                    Self::Gone(picked)
                } else {
                    Self::Lines(picked)
                }
            }
        }
    }
}

/// A text field, and how much of it the engine has.
pub(super) struct Typing {
    pub(super) input: Entity<ComposerInput>,
    pub(super) saved: String,
    pub(super) task: Option<Task<()>>,
    /// Why the engine wouldn't take the text, until it is tried again.
    refused: Option<ReviewNotice>,
    _events: Subscription,
}

impl Typing {
    pub(super) fn text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_owned()
    }

    pub(super) fn is_saved(&self, cx: &App) -> bool {
        self.task.is_none() && self.input.read(cx).text() == self.saved
    }
}

pub(super) struct Editor {
    pub(super) id: String,
    pub(super) place: Place,
    /// Being written. One that is done stays only until it is saved.
    pub(super) open: bool,
    pub(super) typing: Typing,
}

impl ReviewDesk {
    pub(super) fn typing(
        id: String,
        input: Entity<ComposerInput>,
        saved: String,
        cx: &mut Context<Self>,
    ) -> Typing {
        let events = cx.subscribe(&input, move |desk: &mut Self, _, event, cx| {
            if matches!(event, ComposerInputEvent::Edited) {
                desk.save(&id, cx);
                cx.notify();
            }
        });
        Typing {
            input,
            saved,
            task: None,
            refused: None,
            _events: events,
        }
    }

    fn typing_of(&mut self, id: &str) -> Option<&mut Typing> {
        if id == SUMMARY {
            return Some(&mut self.summary);
        }
        self.editors
            .iter_mut()
            .find(|editor| editor.id == id)
            .map(|editor| &mut editor.typing)
    }

    /// Every field, the summary first.
    fn fields(&self) -> Vec<String> {
        std::iter::once(SUMMARY.to_owned())
            .chain(self.editors.iter().map(|editor| editor.id.clone()))
            .collect()
    }

    /// The request that saves `text`, or nothing when there's nothing to keep.
    fn edit_for(&self, id: &str, text: String) -> Option<ReviewEdit> {
        if id == SUMMARY {
            return Some(ReviewEdit::Summary { body: text });
        }
        let id = id.to_owned();
        let editor = self.editors.iter().find(|editor| editor.id == id)?;
        if editor.place == Place::Kept || !editor.typing.saved.is_empty() {
            return Some(ReviewEdit::Text { id, body: text });
        }
        if text.trim().is_empty() {
            return None;
        }
        match &editor.place {
            Place::Lines(lines) | Place::Gone(lines) => Some(ReviewEdit::Comment {
                id,
                body: text,
                path: lines.path.clone(),
                side: lines.side,
                start_line: lines.start,
                line: lines.line,
                head_ref_oid: lines.head.clone(),
                base_ref_oid: lines.base.clone(),
                misplaced: matches!(editor.place, Place::Gone(_)),
            }),
            Place::Reply(thread_id) => Some(ReviewEdit::Reply {
                id,
                thread_id: thread_id.clone(),
                body: text,
            }),
            Place::Kept => None,
        }
    }

    /// Keep saving one field until what is typed is what is saved.
    fn save(&mut self, id: &str, cx: &mut Context<Self>) {
        let idle = |typing: &mut Typing| typing.task.is_none();
        if !self.typing_of(id).is_some_and(idle) || self.unsaved(id, cx).is_none() {
            return;
        }
        let field = id.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let mut wait = SAVE_AFTER;
            loop {
                let mut waited = Duration::ZERO;
                while waited < wait && !this.read_with(cx, |desk, _| desk.hurry).unwrap_or(true) {
                    cx.background_executor().timer(LOOK_AGAIN).await;
                    waited += LOOK_AGAIN;
                }
                let next = this.update(cx, |desk, cx| {
                    let next = desk.unsaved(&field, cx);
                    if next.is_none() {
                        desk.settle(&field, cx);
                    }
                    next.map(|(edit, text)| (desk.edit(edit), text))
                });
                let Ok(Some((request, text))) = next else {
                    return;
                };
                let result = match request {
                    Some(request) => request.await,
                    None => Err(ReviewNotice::Disconnected { sending: false }),
                };
                let again = this.update(cx, |desk, cx| desk.saved(&field, text, result, cx));
                match again {
                    Ok(Some(after)) => wait = after,
                    _ => return,
                }
            }
        });
        if let Some(typing) = self.typing_of(id) {
            typing.task = Some(task);
            typing.refused = None;
        }
    }

    /// Save every field now, also the ones whose last attempt was refused.
    pub(super) fn save_now(&mut self, cx: &mut Context<Self>) {
        self.hurry = true;
        for id in self.fields() {
            self.save(&id, cx);
        }
    }

    /// The engine answered a save. Returns when to look for the next one.
    fn saved(
        &mut self,
        id: &str,
        text: String,
        result: Result<ReviewReply, ReviewNotice>,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        cx.notify();
        if let Ok(reply) = &result {
            self.revision = self.revision.max(reply.revision);
        }
        // Without its field, the text goes on in another one.
        let typing = self.typing_of(id)?;
        match result {
            Ok(_) => {
                typing.saved = text;
                // Another field may still be refused.
                self.notice = self.refusal();
                Some(SAVE_AFTER)
            }
            Err(notice) => {
                let refused = matches!(notice, ReviewNotice::Said(_));
                if refused {
                    // The same text would be refused again.
                    typing.task = None;
                    typing.refused = Some(notice.clone());
                }
                self.notice = Some(notice);
                (!refused).then_some(SAVE_AGAIN)
            }
        }
    }

    /// The first refusal nobody has tried to get past yet.
    fn refusal(&self) -> Option<ReviewNotice> {
        let editors = self.editors.iter().map(|editor| &editor.typing);
        let mut fields = editors.chain([&self.summary]);
        fields.find_map(|typing| typing.refused.clone())
    }

    fn unsaved(&mut self, id: &str, cx: &App) -> Option<(ReviewEdit, String)> {
        let typing = self.typing_of(id)?;
        let text = typing.text(cx);
        if text == typing.saved {
            return None;
        }
        Some((self.edit_for(id, text.clone())?, text))
    }

    /// Nothing of this field is on its way anymore.
    pub(super) fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(typing) = self.typing_of(id) {
            typing.task = None;
        }
        self.catch_up(id, cx);
        self.editors.retain(|editor| editor.open || editor.id != id);
        cx.notify();
    }

    pub(super) fn catch_up_all(&mut self, cx: &mut Context<Self>) {
        for id in self.fields() {
            self.catch_up(&id, cx);
        }
    }

    /// Show what the engine has now, when a field holds nothing it doesn't.
    fn catch_up(&mut self, id: &str, cx: &mut Context<Self>) {
        // A frame from before the last answer still says what was saved then.
        let Some(review) = self.review.as_ref().filter(|_| !self.is_behind()) else {
            return;
        };
        let there = match id {
            SUMMARY => Some(review.summary.clone()),
            id => review.draft(id).map(|draft| draft.body.clone()),
        };
        let (Some(there), Some(typing)) = (there, self.typing_of(id)) else {
            return;
        };
        if !typing.is_saved(cx) || typing.saved == there {
            return;
        }
        typing.saved.clone_from(&there);
        let input = typing.input.clone();
        input.update(cx, |input, cx| input.set_text(there, cx));
    }

    /// The page is closing: what was typed in the last moment still counts.
    pub(super) fn save_the_rest(&mut self, cx: &mut App) {
        for id in self.fields() {
            let edit = self.unsaved(&id, cx);
            if let Some(request) = edit.and_then(|(edit, _)| self.edit(edit)) {
                cx.spawn(async move |_| request.await).detach();
            }
        }
    }

    /// Whether everything typed is saved; `None` while it is being saved.
    pub(super) fn is_saved(&self, cx: &App) -> Option<bool> {
        let mut fields = self
            .editors
            .iter()
            .map(|editor| &editor.typing)
            .chain([&self.summary]);
        let blank = |typing: &Typing| typing.saved.is_empty() && typing.text(cx).trim().is_empty();
        let unsaved = |typing: &&Typing| !typing.is_saved(cx) && !blank(typing);
        match fields.find(unsaved) {
            None => Some(true),
            Some(typing) if typing.task.is_none() => Some(false),
            Some(_) => match self.notice {
                Some(ReviewNotice::Disconnected { .. }) => Some(false),
                _ => None,
            },
        }
    }
}
