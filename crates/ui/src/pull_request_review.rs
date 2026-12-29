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
    ReviewDraft, ReviewEdit, ReviewProblem, ReviewProblemKind, ReviewReply, ReviewSend,
    ReviewVerdict, SentReview,
};
use zuse_rpc::methods;

mod saving;
use saving::{Editor, LOOK_AGAIN, Place, SUMMARY, Typing};

/// How long a review may take to show what the engine already answered with.
const LATEST: Duration = Duration::from_secs(5);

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
    verdict: ReviewVerdict,
    /// A press on a button that posts, until its answer: the comment, or
    /// `None` for the whole review.
    pressed: Option<Option<String>>,
    hurry: bool,
    viewed: HashMap<String, Told>,
    resolved: HashMap<String, Told>,
    notice: Option<ReviewNotice>,
    dismissed: Option<ReviewNotice>,
    watch: Option<Task<()>>,
    state_changes: Subscription,
}

impl EventEmitter<ReviewPosted> for ReviewDesk {}

impl ReviewDesk {
    pub(crate) fn new(
        state: Entity<AppState>,
        url: String,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            ComposerInput::new("", cx)
                .with_text_metrics(13.0, 20.0)
                .with_viewport_height(96.0)
                .with_enter_newline()
                .with_tab_stop()
        });
        let state_changes = cx.observe(&state, |desk: &mut Self, _, cx| desk.connect(cx));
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
            state_changes,
        };
        desk.ask(cx);
        desk.connect(cx);
        desk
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
        // The first frame of a connection is never an old one.
        self.revision = 0;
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

    /// Go on with what is being written over another connection to the host.
    pub(crate) fn rebind(&mut self, state: Entity<AppState>, cx: &mut Context<Self>) {
        self.state_changes = cx.observe(&state, |desk: &mut Self, _, cx| desk.connect(cx));
        self.state = state;
        self.connect(cx);
        cx.notify();
    }

    fn accept(&mut self, review: PullRequestReview, cx: &mut Context<Self>) {
        self.revision = self.revision.max(review.revision);
        self.viewed.retain(|_, told| !told.confirmed);
        let before = self.review.replace(review);
        let posted = before.as_ref().is_some_and(|before| {
            let sent = self.review.as_ref().and_then(|review| review.sent.as_ref());
            sent.is_some() && before.sent.as_ref() != sent
        });
        for draft in before.into_iter().flat_map(|before| before.drafts) {
            self.outlive(&draft, cx);
        }
        self.catch_up_all(cx);
        if posted {
            self.verdict = ReviewVerdict::Comment;
            cx.emit(ReviewPosted);
        }
        self.ask(cx);
        cx.notify();
    }

    /// Sent or deleted from another window while it was being changed here:
    /// what was typed since stays, as a comment of its own.
    fn outlive(&mut self, draft: &ReviewDraft, cx: &mut Context<Self>) {
        let there = |review: &PullRequestReview| review.draft(&draft.id).is_some();
        if self.review.as_ref().is_some_and(there) {
            return;
        }
        let Some(ix) = self.editors.iter().position(|e| e.id == draft.id) else {
            return;
        };
        let editor = self.editors.remove(ix);
        if editor.typing.is_saved(cx) {
            return;
        }
        self.notice = None;
        let id = self.start(Place::of(draft), cx);
        if let Some(input) = self.editor(&id).cloned() {
            let text = editor.typing.text(cx);
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
        if draft.misplaced {
            self.done(&id, cx);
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

    /// The verdict to send: only a comment when GitHub doesn't take more
    /// from this account.
    pub(crate) fn verdict(&self) -> ReviewVerdict {
        match self.access().and_then(|access| access.verdict_blocked) {
            Some(_) => ReviewVerdict::Comment,
            None => self.verdict,
        }
    }

    /// Pick a verdict. One that is on its way stays what the button said.
    pub(crate) fn pick(&mut self, verdict: ReviewVerdict, cx: &mut Context<Self>) {
        if !self.is_busy() {
            self.verdict = verdict;
            self.ask(cx);
            cx.notify();
        }
    }

    /// The empty summary asks for what its verdict needs.
    fn ask(&self, cx: &mut Context<Self>) {
        let verdict = self.verdict();
        let hint = tr(cx, |l| match verdict {
            ReviewVerdict::Comment => msg::hint_comment(l),
            ReviewVerdict::Approve => msg::hint_approve(l),
            ReviewVerdict::RequestChanges => msg::hint_request_changes(l),
        });
        let summary = &self.summary.input;
        summary.update(cx, |input, cx| input.set_placeholder(hint, cx));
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
            .filter(|editor| !matches!(editor.place, Place::Gone(_)))
            .filter(|editor| review.draft(&editor.id).is_none());
        kept.map(|draft| &draft.id)
            .chain(new.map(|editor| &editor.id))
            .filter(|id| written(id))
            .cloned()
            .collect()
    }

    /// The button of this comment, or of the review for `None`, was pressed
    /// and hasn't been answered. The review takes every comment along.
    pub(crate) fn is_sending(&self, id: Option<&str>) -> bool {
        let pressed = self.pressed.as_ref().map(Option::as_deref);
        if pressed.is_some_and(|what| what.is_none() || what == id) {
            return true;
        }
        let sending = self.review().and_then(|review| review.sending.as_ref());
        sending.is_some_and(|sending| {
            sending.verdict.is_some()
                || id.is_some_and(|id| sending.drafts.iter().any(|draft| draft == id))
        })
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.pressed.is_some() || self.review().is_some_and(|review| review.sending.is_some())
    }

    /// The review that was sent, while nothing new has been written.
    pub(crate) fn finished(&self, cx: &App) -> Option<(ReviewVerdict, &SentReview)> {
        let sent = self.review()?.sent.as_ref()?;
        let nothing_new = self.ready(cx).is_empty()
            && self.misplaced().next().is_none()
            && self.summary.text(cx).trim().is_empty()
            && self.notice().is_none()
            && !self.is_busy();
        Some((sent.verdict.filter(|_| nothing_new)?, sent))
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
        let id = there.unwrap_or_else(|| self.start(Place::Lines(lines), cx));
        self.focus(&id, window, cx);
    }

    /// Open the reply to a thread, or the one already started.
    pub(crate) fn reply(&mut self, thread: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.reply_to(thread) {
            Some(id) => self.change(&id, window, cx),
            None => {
                let id = self.start(Place::Reply(thread.to_owned()), cx);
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

    fn start(&mut self, place: Place, cx: &mut Context<Self>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        self.open_editor(id.clone(), place, String::new(), cx);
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
        let Some(request) = request else { return };
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |desk, cx| {
                if desk.answer(result, cx) {
                    // Its comments are drafts here now, and gone from GitHub.
                    cx.emit(ReviewPosted);
                }
            });
        })
        .detach();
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
        if let Some(ReviewNotice::Problem(problem)) = &self.notice
            && problem.kind == ReviewProblemKind::NewCommits
        {
            // It asks to look at them, so they have to be on screen.
            cx.emit(ReviewPosted);
        }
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
        self.notice = None;
        self.dismissed = None;
        // What the button said when it was pressed.
        let verdict = self.verdict();
        let words = self.words(id.as_deref(), cx);
        self.save_now(cx);
        cx.spawn(async move |this, cx| {
            // What is on screen goes out, not what was saved a moment ago.
            let mut late = Duration::ZERO;
            let saved = loop {
                let look = |desk: &Self, cx: &App| (desk.is_saved(cx), desk.is_behind());
                match this.read_with(cx, look) {
                    Ok((Some(saved), behind)) if !saved || !behind => break saved,
                    Ok((Some(_), _)) if late > LATEST => break false,
                    Ok((saved, _)) => {
                        cx.background_executor().timer(LOOK_AGAIN).await;
                        if saved.is_some() {
                            late += LOOK_AGAIN;
                        }
                    }
                    Err(_) => return,
                }
            };
            let request = this.update(cx, |desk, cx| {
                desk.hurry = false;
                if !saved {
                    let lost = ReviewNotice::Disconnected { sending: false };
                    desk.notice.get_or_insert(lost);
                    return None;
                }
                // Changed somewhere else in the meantime: nobody here has
                // read that yet.
                if desk.words(id.as_deref(), cx) != words {
                    let kind = ReviewProblemKind::Changed;
                    let problem = ReviewProblem { kind, detail: None };
                    desk.notice = Some(ReviewNotice::Problem(problem));
                    return None;
                }
                let what = match id {
                    Some(id) => ReviewSend::Draft { id },
                    None => ReviewSend::Review {
                        verdict,
                        revision: desk.revision,
                    },
                };
                desk.call(
                    methods::SEND_PULL_REQUEST_REVIEW,
                    serde_json::json!({ "headRefOid": head, "what": what }),
                )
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

    /// The engine has answered with a newer review than is on screen.
    fn is_behind(&self) -> bool {
        let shown = self.review.as_ref().map_or(0, |review| review.revision);
        shown < self.revision
    }

    /// Everything a press would post: one comment, or the whole review.
    fn words(&self, id: Option<&str>, cx: &App) -> Vec<String> {
        if let Some(id) = id {
            return vec![self.text(id, cx)];
        }
        let comments = self.ready(cx);
        std::iter::once(self.summary.text(cx))
            .chain(comments.iter().map(|id| self.text(id, cx)))
            .collect()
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
