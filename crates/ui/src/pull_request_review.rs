//! One pull request's review on this window: what the engine keeps of it, and
//! the text being typed. The engine owns the comments and posts them; this
//! saves what is typed as it is typed, so closing the page loses nothing.
use crate::composer::{ComposerInput, ComposerInputEvent};
use crate::localization::message as tr;
use crate::state::{AppState, EngineHandle};
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable, Subscription, Task, Window,
};
use std::collections::HashMap;
use std::time::Duration;
use zuse_i18n::messages::review as msg;
use zuse_protocol::code_review::FindingSide;
use zuse_protocol::pull_request_review::{
    CAPABILITY, DraftPlace, EditPullRequestReview, FileViewed, PullRequestReview, ReviewAccess,
    ReviewDraft, ReviewEdit, ReviewProblem, ReviewReply, ReviewSend, ReviewVerdict,
};
use zuse_rpc::methods;

/// Typing is saved this long after it pauses, or sooner when it is sent.
const SAVE_AFTER: Duration = Duration::from_millis(300);
const SAVE_AGAIN: Duration = Duration::from_secs(3);
const LOOK_AGAIN: Duration = Duration::from_millis(30);

/// Something on GitHub changed, so the page has to be read again.
pub(crate) struct ReviewPosted;

/// Lines of the changes someone picked to comment on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PickedLines {
    pub path: String,
    pub side: FindingSide,
    pub start: u32,
    pub line: u32,
    pub head: String,
    pub base: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Lines(PickedLines),
    Reply(String),
    /// It exists already; only its text changes.
    Kept,
}

/// Text on its way to the engine, one request at a time and in order.
struct Typing {
    input: Entity<ComposerInput>,
    saved: String,
    task: Option<Task<()>>,
    _events: Subscription,
}

impl Typing {
    fn text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_owned()
    }

    fn is_saved(&self, cx: &App) -> bool {
        self.task.is_none() && self.input.read(cx).text() == self.saved
    }
}

struct Editor {
    id: String,
    place: Place,
    /// Being written. One that is done stays only until it is saved.
    open: bool,
    typing: Typing,
}

/// Something GitHub was told that this page hasn't read back yet.
struct Told {
    value: bool,
    confirmed: bool,
}

/// What didn't work, for the page to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReviewNotice {
    Problem(ReviewProblem),
    /// The engine couldn't be reached. Sending may still have gone through.
    Disconnected {
        sending: bool,
    },
    /// The engine's own words.
    Said(String),
}

/// A comment to show under its last line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlacedDraft {
    pub id: String,
    pub path: String,
    pub side: FindingSide,
    pub start: u32,
    pub line: u32,
    /// It is being written, so its lines are marked.
    pub open: bool,
}

pub(crate) struct ReviewDesk {
    state: Entity<AppState>,
    url: String,
    target: Option<String>,
    engine: Option<EngineHandle>,
    review: Option<PullRequestReview>,
    /// The newest revision the engine answered with, which the watch may not
    /// have shown yet.
    revision: i64,
    editors: Vec<Editor>,
    summary: Typing,
    pub(crate) verdict: ReviewVerdict,
    /// A press on a button that posts, until its answer: the comment, or
    /// `None` for the whole review.
    pressed: Option<Option<String>>,
    hurry: bool,
    viewed: HashMap<String, Told>,
    resolved: HashMap<String, Told>,
    notice: Option<ReviewNotice>,
    dismissed: Option<ReviewNotice>,
    watch: Option<Task<()>>,
    _state: Subscription,
}

impl EventEmitter<ReviewPosted> for ReviewDesk {}

/// What the summary's text is saved as; comments have ids of their own.
const SUMMARY: &str = "";

impl ReviewDesk {
    pub(crate) fn new(
        state: Entity<AppState>,
        url: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let hint = tr(cx, msg::summary_hint);
        let input = cx.new(|cx| {
            ComposerInput::new(hint, cx)
                .with_text_metrics(13.0, 20.0)
                .with_viewport_height(96.0)
                .with_enter_newline()
                .with_tab_stop()
        });
        let observe = cx.observe(&state, |desk: &mut Self, _, cx| desk.connect(cx));
        cx.on_release(|desk, cx| desk.save_the_rest(cx)).detach();
        let mut desk = Self {
            state,
            url,
            target,
            engine: None,
            review: None,
            revision: 0,
            editors: Vec::new(),
            summary: Self::typing(SUMMARY.into(), input, String::new(), cx),
            verdict: ReviewVerdict::Comment,
            pressed: None,
            hurry: false,
            viewed: HashMap::new(),
            resolved: HashMap::new(),
            notice: None,
            dismissed: None,
            watch: None,
            _state: observe,
        };
        desk.connect(cx);
        desk
    }

    fn typing(
        id: String,
        input: Entity<ComposerInput>,
        saved: String,
        cx: &mut Context<Self>,
    ) -> Typing {
        let events = cx.subscribe(&input, move |desk: &mut Self, _, event, cx| match event {
            ComposerInputEvent::Edited => {
                desk.save(&id, cx);
                cx.notify();
            }
            ComposerInputEvent::ModifiedSubmitted if id != SUMMARY => desk.done(&id, cx),
            _ => {}
        });
        Typing {
            input,
            saved,
            task: None,
            _events: events,
        }
    }

    /// Follow the engine that hosts this pull request, and only that one: a
    /// draft kept somewhere else would seem lost.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let engine = state.engine().cloned().filter(|engine| {
            let device = self
                .target
                .as_deref()
                .unwrap_or(&engine.engine_info().device_id);
            state.device_supports(device, CAPABILITY)
        });
        let same = match (&self.engine, &engine) {
            (Some(a), Some(b)) => a.same_connection(b),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.engine = engine.clone();
        let Some(engine) = engine else {
            self.watch = None;
            return;
        };
        let params = self.params(serde_json::json!({}));
        self.watch = Some(cx.spawn(async move |this, cx| {
            let mut delay = 1;
            loop {
                let stream = engine
                    .client()
                    .subscribe_checked(methods::WATCH_PULL_REQUEST_REVIEW, params.clone())
                    .await;
                if let Ok(mut stream) = stream {
                    while let Some(value) = stream.recv().await {
                        let Ok(review) = serde_json::from_value(value) else {
                            break;
                        };
                        if this.update(cx, |desk, cx| desk.accept(review, cx)).is_err() {
                            return;
                        }
                        delay = 1;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                delay = (delay * 2).min(60);
            }
        }));
    }

    fn accept(&mut self, review: PullRequestReview, cx: &mut Context<Self>) {
        // A frame from before the last answer still says what was saved then.
        let current = review.revision >= self.revision;
        let before = self.review.replace(review);
        let Some(review) = &self.review else { return };
        self.revision = self.revision.max(review.revision);
        let posted = before
            .as_ref()
            .is_some_and(|before| review.sent.is_some() && before.sent != review.sent);
        // The other end has it now: sent from here, or changed elsewhere.
        if current && self.summary.is_saved(cx) && self.summary.saved != review.summary {
            let summary = review.summary.clone();
            self.summary.saved.clone_from(&summary);
            self.summary
                .input
                .update(cx, |input, cx| input.set_text(summary, cx));
        }
        self.viewed.retain(|_, told| !told.confirmed);
        let review = review.clone();
        let gone = |editor: &Editor| {
            before
                .as_ref()
                .is_some_and(|b| b.draft(&editor.id).is_some())
                && review.draft(&editor.id).is_none()
        };
        let (gone, kept): (Vec<_>, Vec<_>) = self.editors.drain(..).partition(gone);
        self.editors = kept;
        for editor in gone {
            // Sent or deleted from another window while it was being changed
            // here: what was typed since stays, as a comment of its own.
            if editor.typing.is_saved(cx) {
                continue;
            }
            if let Some(draft) = before.as_ref().and_then(|b| b.draft(&editor.id)) {
                let place = self.place_of(draft, &review.head_ref_oid);
                let text = editor.typing.text(cx);
                if let Some(place) = place {
                    let id = self.start(place, String::new(), cx);
                    if let Some(editor) = self.editors.iter().find(|editor| editor.id == id) {
                        let input = editor.typing.input.clone();
                        input.update(cx, |input, cx| input.set_text(text, cx));
                    }
                }
            }
        }
        if posted {
            self.verdict = ReviewVerdict::Comment;
            cx.emit(ReviewPosted);
        }
        cx.notify();
    }

    fn place_of(&self, draft: &ReviewDraft, head: &str) -> Option<Place> {
        match &draft.place {
            DraftPlace::Reply { thread_id } => Some(Place::Reply(thread_id.clone())),
            DraftPlace::Lines(lines) if !draft.misplaced => Some(Place::Lines(PickedLines {
                path: lines.path.clone(),
                side: lines.side,
                start: lines.start_line,
                line: lines.line,
                head: head.to_owned(),
                base: String::new(),
            })),
            DraftPlace::Lines(_) => None,
        }
    }

    fn params(&self, mut extra: serde_json::Value) -> serde_json::Value {
        extra["url"] = self.url.clone().into();
        extra["targetDeviceId"] = self.target.clone().into();
        extra
    }

    fn call(
        &self,
        method: &'static str,
        extra: serde_json::Value,
    ) -> Option<impl Future<Output = Result<ReviewReply, ReviewNotice>> + use<>> {
        let engine = self.engine.clone()?;
        let params = self.params(extra);
        Some(async move {
            let value =
                engine
                    .client()
                    .call(method, params)
                    .await
                    .map_err(|error| match error {
                        zuse_rpc::RpcError::Failed(said) => ReviewNotice::Said(said),
                        _ => ReviewNotice::Disconnected {
                            sending: method == methods::SEND_PULL_REQUEST_REVIEW,
                        },
                    })?;
            Ok(serde_json::from_value(value).unwrap_or_default())
        })
    }

    fn edit(
        &self,
        edit: ReviewEdit,
    ) -> Option<impl Future<Output = Result<ReviewReply, ReviewNotice>> + use<>> {
        let url = self.url.clone();
        self.call(
            methods::EDIT_PULL_REQUEST_REVIEW,
            serde_json::to_value(EditPullRequestReview { url, edit }).ok()?,
        )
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

    /// The request that saves `text`, or nothing when there's nothing to keep.
    fn edit_for(&self, id: &str, text: String) -> Option<ReviewEdit> {
        if id == SUMMARY {
            return Some(ReviewEdit::Summary { body: text });
        }
        let id = id.to_owned();
        let editor = self.editors.iter().find(|editor| editor.id == id)?;
        let new = editor.typing.saved.is_empty();
        let blank = text.trim().is_empty();
        match &editor.place {
            Place::Lines(lines) if new && !blank => Some(ReviewEdit::Comment {
                id,
                body: text,
                path: lines.path.clone(),
                side: lines.side,
                start_line: lines.start,
                line: lines.line,
                head_ref_oid: lines.head.clone(),
                base_ref_oid: lines.base.clone(),
            }),
            Place::Reply(thread_id) if new && !blank => Some(ReviewEdit::Reply {
                id,
                thread_id: thread_id.clone(),
                body: text,
            }),
            place => (!new || *place == Place::Kept).then_some(ReviewEdit::Text { id, body: text }),
        }
    }

    /// Keep saving one field until what is typed is what is saved.
    fn save(&mut self, id: &str, cx: &mut Context<Self>) {
        let idle = |typing: &mut Typing| typing.task.is_none();
        if !self.typing_of(id).is_some_and(idle) {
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
        let refused = matches!(result, Err(ReviewNotice::Said(_)));
        match result {
            Ok(reply) => {
                self.revision = self.revision.max(reply.revision);
                self.notice = None;
                self.typing_of(id)?.saved = text;
                Some(SAVE_AFTER)
            }
            Err(notice) => {
                self.notice = Some(notice);
                if refused {
                    // The same text would be refused again.
                    self.typing_of(id)?.task = None;
                    return None;
                }
                Some(SAVE_AGAIN)
            }
        }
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
    fn settle(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(typing) = self.typing_of(id) {
            typing.task = None;
        }
        self.editors.retain(|editor| editor.open || editor.id != id);
        cx.notify();
    }

    /// The page is closing: what was typed in the last moment still counts.
    fn save_the_rest(&mut self, cx: &mut App) {
        let fields: Vec<String> = std::iter::once(SUMMARY.to_owned())
            .chain(self.editors.iter().map(|editor| editor.id.clone()))
            .collect();
        for id in fields {
            let edit = self.unsaved(&id, cx);
            if let Some(request) = edit.and_then(|(edit, _)| self.edit(edit)) {
                cx.spawn(async move |_| request.await).detach();
            }
        }
    }

    /// The host keeps reviews and has answered.
    pub(crate) fn review(&self) -> Option<&PullRequestReview> {
        self.review.as_ref().filter(|_| self.engine.is_some())
    }

    pub(crate) fn access(&self) -> Option<&ReviewAccess> {
        self.review()?.access.as_ref()
    }

    /// Whether to offer writing a comment at all.
    pub(crate) fn can_comment(&self) -> bool {
        self.review().is_some() && self.access().is_none_or(|access| access.blocked.is_none())
    }

    pub(crate) fn summary(&self) -> &Entity<ComposerInput> {
        &self.summary.input
    }

    /// What to say didn't work, until it was read or something else happens.
    pub(crate) fn notice(&self) -> Option<ReviewNotice> {
        let problem = self.review().and_then(|review| review.problem.clone());
        problem
            .map(ReviewNotice::Problem)
            .or(self.notice.clone())
            .filter(|notice| self.dismissed.as_ref() != Some(notice))
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.dismissed = self.notice();
        cx.notify();
    }

    /// The text field of a comment being written, while it is open.
    pub(crate) fn editor(&self, id: &str) -> Option<&Entity<ComposerInput>> {
        self.editors
            .iter()
            .find(|editor| editor.open && editor.id == id)
            .map(|editor| &editor.typing.input)
    }

    /// A comment as it reads now, saved or not.
    pub(crate) fn text(&self, id: &str, cx: &App) -> String {
        if let Some(editor) = self.editors.iter().find(|editor| editor.id == id) {
            return editor.typing.text(cx);
        }
        self.review()
            .and_then(|review| review.draft(id))
            .map(|draft| draft.body.clone())
            .unwrap_or_default()
    }

    /// Comments on lines, including ones without any text yet.
    pub(crate) fn placed(&self) -> Vec<PlacedDraft> {
        let Some(review) = self.review() else {
            return Vec::new();
        };
        let kept = review.drafts.iter().filter_map(|draft| match &draft.place {
            DraftPlace::Lines(lines) if !draft.misplaced => Some(PlacedDraft {
                id: draft.id.clone(),
                path: lines.path.clone(),
                side: lines.side,
                start: lines.start_line,
                line: lines.line,
                open: self.editor(&draft.id).is_some(),
            }),
            _ => None,
        });
        let new = self
            .editors
            .iter()
            .filter_map(|editor| match &editor.place {
                Place::Lines(lines) if review.draft(&editor.id).is_none() => Some(PlacedDraft {
                    id: editor.id.clone(),
                    path: lines.path.clone(),
                    side: lines.side,
                    start: lines.start,
                    line: lines.line,
                    open: editor.open,
                }),
                _ => None,
            });
        kept.chain(new).collect()
    }

    /// The reply being written to a thread.
    pub(crate) fn reply_to(&self, thread: &str) -> Option<String> {
        let new = self
            .editors
            .iter()
            .find(|editor| matches!(&editor.place, Place::Reply(id) if id == thread));
        new.map(|editor| editor.id.clone())
            .or_else(|| self.review()?.reply(thread).map(|draft| draft.id.clone()))
    }

    /// Text the engine doesn't have yet.
    pub(crate) fn has_unsaved(&self, cx: &App) -> bool {
        self.is_saved(cx) != Some(true)
    }

    /// Comments that have nowhere to go anymore.
    pub(crate) fn misplaced(&self) -> impl Iterator<Item = &ReviewDraft> {
        self.review()
            .into_iter()
            .flat_map(|review| &review.drafts)
            .filter(|draft| draft.misplaced)
    }

    /// The comments sending the review would post.
    pub(crate) fn ready(&self, cx: &App) -> Vec<String> {
        let Some(review) = self.review() else {
            return Vec::new();
        };
        let written = |id: &str| !self.text(id, cx).trim().is_empty();
        let kept = review.drafts.iter().filter(|draft| !draft.misplaced);
        let new = self
            .editors
            .iter()
            .filter(|editor| review.draft(&editor.id).is_none());
        kept.map(|draft| &draft.id)
            .chain(new.map(|editor| &editor.id))
            .filter(|id| written(id))
            .cloned()
            .collect()
    }

    /// The button of this comment, or of the review for `None`, was pressed
    /// and hasn't been answered.
    pub(crate) fn is_sending(&self, id: Option<&str>) -> bool {
        if self
            .pressed
            .as_ref()
            .is_some_and(|what| what.as_deref() == id)
        {
            return true;
        }
        let sending = self.review().and_then(|review| review.sending.as_ref());
        sending.is_some_and(|sending| match id {
            Some(id) => sending.drafts.iter().any(|draft| draft == id),
            None => sending.verdict.is_some(),
        })
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.pressed.is_some() || self.review().is_some_and(|review| review.sending.is_some())
    }

    /// Open a field for a comment on these lines.
    pub(crate) fn comment_on(
        &mut self,
        lines: PickedLines,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let there = self
            .editors
            .iter()
            .find(|editor| editor.open && editor.place == Place::Lines(lines.clone()))
            .map(|editor| editor.id.clone());
        let id = there.unwrap_or_else(|| self.start(Place::Lines(lines), String::new(), cx));
        self.focus(&id, window, cx);
    }

    /// Open the reply to a thread, or the one already started.
    pub(crate) fn reply(&mut self, thread: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.reply_to(thread) {
            Some(id) => self.change(&id, window, cx),
            None => {
                let id = self.start(Place::Reply(thread.to_owned()), String::new(), cx);
                self.focus(&id, window, cx);
            }
        }
    }

    /// Open a comment to change its text.
    pub(crate) fn change(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sending(Some(id)) {
            return;
        }
        if let Some(editor) = self.editors.iter_mut().find(|editor| editor.id == id) {
            editor.open = true;
        } else {
            let text = self.text(id, cx);
            self.open_editor(id.to_owned(), Place::Kept, text, cx);
        }
        self.focus(id, window, cx);
    }

    fn start(&mut self, place: Place, text: String, cx: &mut Context<Self>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.open_editor(id.clone(), place, text, cx);
        id
    }

    fn open_editor(&mut self, id: String, place: Place, text: String, cx: &mut Context<Self>) {
        let hint = if matches!(place, Place::Reply(_)) {
            tr(cx, msg::reply_hint)
        } else {
            tr(cx, msg::comment_hint)
        };
        let input = cx.new(|cx| {
            let mut input = ComposerInput::new(hint, cx)
                .with_text_metrics(13.0, 20.0)
                .with_viewport_height(160.0)
                .with_enter_newline()
                .with_tab_stop();
            input.set_text(text.clone(), cx);
            input
        });
        let typing = Self::typing(id.clone(), input, text, cx);
        self.editors.push(Editor {
            id,
            place,
            open: true,
            typing,
        });
        cx.notify();
    }

    fn focus(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = self.editor(id) {
            window.focus(&input.read(cx).focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Done writing: it stays as a draft, or goes when it says nothing.
    pub(crate) fn done(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.text(id, cx).trim().is_empty() {
            self.discard(id, cx);
            return;
        }
        if let Some(editor) = self.editors.iter_mut().find(|editor| editor.id == id) {
            editor.open = false;
            if editor.typing.is_saved(cx) {
                self.settle(id, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn discard(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.is_sending(Some(id)) {
            return;
        }
        let kept = self.review().is_some_and(|r| r.draft(id).is_some());
        let editor = self.editors.iter().position(|editor| editor.id == id);
        let written = editor.is_some_and(|ix| {
            let typing = &self.editors[ix].typing;
            typing.task.is_some() || !typing.saved.is_empty()
        });
        if let Some(ix) = editor {
            self.editors.remove(ix);
        }
        if kept || written {
            self.run(self.edit(ReviewEdit::Remove { id: id.to_owned() }), cx);
        }
        cx.notify();
    }

    pub(crate) fn move_to_summary(&mut self, id: &str, cx: &mut Context<Self>) {
        self.run(
            self.edit(ReviewEdit::MoveToSummary { id: id.to_owned() }),
            cx,
        );
    }

    /// Continue here the review this account started on GitHub.
    pub(crate) fn import(&mut self, cx: &mut Context<Self>) {
        let request = self.call(methods::IMPORT_PULL_REQUEST_REVIEW, serde_json::json!({}));
        self.run(request, cx);
    }

    /// Ask for something whose result arrives with the review.
    fn run(
        &mut self,
        request: Option<impl Future<Output = Result<ReviewReply, ReviewNotice>> + 'static>,
        cx: &mut Context<Self>,
    ) {
        let Some(request) = request else { return };
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |desk, cx| desk.answer(result, cx));
        })
        .detach();
    }

    /// Note an answer; whether it worked.
    fn answer(
        &mut self,
        result: Result<ReviewReply, ReviewNotice>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.notice = match result {
            Ok(reply) => {
                self.revision = self.revision.max(reply.revision);
                reply.problem.map(ReviewNotice::Problem)
            }
            Err(notice) => Some(notice),
        };
        cx.notify();
        self.notice.is_none()
    }

    /// Post one comment, or the whole review. `head` is the commit on screen.
    /// Pressing again before the answer does nothing.
    pub(crate) fn post(&mut self, id: Option<String>, head: String, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.pressed = Some(id.clone());
        self.hurry = true;
        self.notice = None;
        self.dismissed = None;
        cx.spawn(async move |this, cx| {
            // What is on screen goes out, not what was saved a moment ago.
            let ready = loop {
                match this.read_with(cx, |desk, cx| desk.is_saved(cx)) {
                    Ok(Some(ready)) => break ready,
                    Ok(None) => cx.background_executor().timer(LOOK_AGAIN).await,
                    Err(_) => return,
                }
            };
            let request = this.update(cx, |desk, _| {
                desk.hurry = false;
                let what = match id {
                    Some(id) => ReviewSend::Draft { id },
                    None => ReviewSend::Review {
                        verdict: desk.verdict,
                        revision: desk.revision,
                    },
                };
                ready.then(|| {
                    desk.call(
                        methods::SEND_PULL_REQUEST_REVIEW,
                        serde_json::json!({ "headRefOid": head, "what": what }),
                    )
                })?
            });
            let result = match request {
                Ok(Some(request)) => Some(request.await),
                Ok(None) => None,
                Err(_) => return,
            };
            let _ = this.update(cx, |desk, cx| {
                desk.pressed = None;
                if let Some(result) = result {
                    desk.answer(result, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Whether everything typed is saved; `None` while it is being saved.
    fn is_saved(&self, cx: &App) -> Option<bool> {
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

    pub(crate) fn resolved(&self, thread: &str) -> Option<bool> {
        self.resolved.get(thread).map(|told| told.value)
    }

    pub(crate) fn resolve(&mut self, thread: String, resolved: bool, cx: &mut Context<Self>) {
        let request = self.call(
            methods::SET_REVIEW_THREAD_RESOLVED,
            serde_json::json!({ "threadId": thread, "resolved": resolved }),
        );
        let Some(request) = request else { return };
        let told = Told {
            value: resolved,
            confirmed: false,
        };
        self.resolved.insert(thread.clone(), told);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |desk, cx| {
                if desk.answer(result, cx) {
                    if let Some(told) = desk.resolved.get_mut(&thread) {
                        told.confirmed = true;
                    }
                    cx.emit(ReviewPosted);
                } else {
                    desk.resolved.remove(&thread);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The page has read the threads again.
    pub(crate) fn threads_read(&mut self) {
        self.resolved.retain(|_, told| !told.confirmed);
    }

    pub(crate) fn viewed(&self, path: &str) -> Option<FileViewed> {
        match self.viewed.get(path) {
            Some(told) => told.value.then_some(FileViewed::Viewed),
            None => self.review()?.files.as_ref()?.get(path).copied(),
        }
    }

    pub(crate) fn set_viewed(&mut self, path: String, viewed: bool, cx: &mut Context<Self>) {
        let request = self.call(
            methods::SET_PULL_REQUEST_FILES_VIEWED,
            serde_json::json!({ "paths": [path], "viewed": viewed }),
        );
        let Some(request) = request else { return };
        let told = Told {
            value: viewed,
            confirmed: false,
        };
        self.viewed.insert(path.clone(), told);
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |desk, cx| {
                let done = desk.answer(result, cx);
                let files = desk.review().and_then(|review| review.files.as_ref());
                let shown = files.and_then(|files| files.get(&path)) == Some(&FileViewed::Viewed);
                // Refused, or the review already says so: it often arrives
                // before the answer.
                if !done || shown == viewed {
                    desk.viewed.remove(&path);
                } else if let Some(told) = desk.viewed.get_mut(&path) {
                    told.confirmed = true;
                }
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests;
