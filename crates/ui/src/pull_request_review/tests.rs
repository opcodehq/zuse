use super::*;
use crate::pull_request_test_support as fixture;
use futures::StreamExt as _;
use gpui::TestAppContext;
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use zuse_protocol::pull_request_review::{
    DraftLines, ReviewProblemKind, SendPullRequestReview, SentReview, SetPullRequestFilesViewed,
};
use zuse_rpc::{RpcError, RpcReply, RpcService};

const URL: &str = "https://github.com/acme/store/pull/7";

/// An engine that keeps one review in memory, and notes what it was asked to post.
struct Host {
    review: watch::Sender<PullRequestReview>,
    posted: Mutex<Vec<ReviewSend>>,
    /// Refuse to save, in these words.
    refuse: Mutex<Option<String>>,
    /// Someone writes this summary in another window right before the next edit.
    meanwhile: Mutex<Option<String>>,
}

impl Host {
    fn new() -> Arc<Self> {
        let review = PullRequestReview {
            url: URL.into(),
            access: Some(ReviewAccess {
                login: "alex".into(),
                ..Default::default()
            }),
            files: Some(Default::default()),
            ..Default::default()
        };
        Arc::new(Self {
            review: watch::Sender::new(review),
            posted: Mutex::default(),
            refuse: Mutex::default(),
            meanwhile: Mutex::default(),
        })
    }

    fn review(&self) -> PullRequestReview {
        self.review.borrow().clone()
    }

    fn change(&self, change: impl FnOnce(&mut PullRequestReview)) -> ReviewReply {
        self.review.send_modify(|review| {
            change(review);
            review.revision += 1;
        });
        ReviewReply {
            revision: self.review.borrow().revision,
            problem: None,
        }
    }

    fn edit(&self, edit: ReviewEdit) -> ReviewReply {
        self.change(|review| match edit {
            ReviewEdit::Comment {
                id,
                body,
                path,
                side,
                start_line,
                line,
                head_ref_oid,
                base_ref_oid,
                misplaced,
            } => review.drafts.push(ReviewDraft {
                id,
                body,
                place: DraftPlace::Lines(DraftLines {
                    path,
                    side,
                    start_line,
                    line,
                    code: String::new(),
                    head_ref_oid,
                    base_ref_oid,
                }),
                misplaced,
            }),
            ReviewEdit::Text { id, body } => {
                for draft in review.drafts.iter_mut().filter(|draft| draft.id == id) {
                    draft.body.clone_from(&body);
                }
            }
            ReviewEdit::Remove { id } => review.drafts.retain(|draft| draft.id != id),
            ReviewEdit::Summary { body } => review.summary = body,
            other => panic!("unexpected edit: {other:?}"),
        })
    }

    fn set_files(&self, paths: &[String], state: FileViewed) -> ReviewReply {
        self.change(|review| {
            let files = review.files.get_or_insert_default();
            files.extend(paths.iter().map(|path| (path.clone(), state)));
        })
    }

    fn post(&self, what: ReviewSend) -> ReviewReply {
        let verdict = match &what {
            ReviewSend::Review { verdict, .. } => Some(*verdict),
            ReviewSend::Draft { .. } => None,
        };
        self.posted.lock().unwrap().push(what);
        self.change(|review| {
            review.drafts.clear();
            review.summary.clear();
            review.sent = Some(SentReview {
                verdict,
                comments: 1,
                at: review.revision + 1,
                ..Default::default()
            });
        })
    }
}

#[async_trait::async_trait]
impl RpcService for Host {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        assert_eq!(params["url"], URL);
        match method {
            methods::WATCH_PULL_REQUEST_REVIEW => {
                let updates = frames(self.review.subscribe());
                Ok(RpcReply::Stream(updates))
            }
            methods::EDIT_PULL_REQUEST_REVIEW => {
                if let Some(why) = self.refuse.lock().unwrap().clone() {
                    return Err(RpcError::Failed(why));
                }
                let request: EditPullRequestReview = serde_json::from_value(params).unwrap();
                if let Some(body) = self.meanwhile.lock().unwrap().take() {
                    self.edit(ReviewEdit::Summary { body });
                }
                if let ReviewEdit::Text { id, .. } = &request.edit
                    && self.review().draft(id).is_none()
                {
                    return Err(RpcError::Failed("It was sent or deleted.".into()));
                }
                RpcReply::value(&self.edit(request.edit))
            }
            methods::SEND_PULL_REQUEST_REVIEW => {
                let request: SendPullRequestReview = serde_json::from_value(params).unwrap();
                assert_eq!(request.head_ref_oid, "head");
                RpcReply::value(&self.post(request.what))
            }
            methods::SET_PULL_REQUEST_FILES_VIEWED => {
                let request: SetPullRequestFilesViewed = serde_json::from_value(params).unwrap();
                assert!(request.viewed);
                RpcReply::value(&self.set_files(&request.paths, FileViewed::Viewed))
            }
            other => panic!("unexpected request: {other}"),
        }
    }
}

fn frames(
    updates: watch::Receiver<PullRequestReview>,
) -> futures::stream::BoxStream<'static, Value> {
    futures::stream::unfold((updates, true), |(mut updates, first)| async move {
        if !first {
            updates.changed().await.ok()?;
        }
        let review = serde_json::to_value(&*updates.borrow_and_update()).unwrap();
        Some((review, (updates, false)))
    })
    .boxed()
}

/// Let time pass until `done`.
fn until(
    cx: &mut gpui::VisualTestContext,
    runtime: &tokio::runtime::Runtime,
    mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    for _ in 0..400 {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        runtime.block_on(tokio::time::sleep(Duration::from_millis(1)));
    }
    panic!("the review never got there");
}

struct Holder(Option<Entity<ReviewDesk>>);

impl gpui::Render for Holder {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        gpui::Empty
    }
}

fn desk(host: &Arc<Host>, cx: &mut App) -> Entity<ReviewDesk> {
    let state = connected(host, cx);
    cx.new(|cx| ReviewDesk::new(state, URL.into(), None, cx))
}

fn connected(host: &Arc<Host>, cx: &mut App) -> Entity<AppState> {
    let state = fixture::state(cx, None);
    state.update(cx, |state, _| {
        let client = zuse_rpc::memory_client(host.clone());
        let engine = EngineHandle::from_test_client(client);
        state.set_test_engine(engine.with_test_capabilities(&[CAPABILITY]));
    });
    state
}

fn retype(desk: &Entity<ReviewDesk>, id: &str, text: &str, cx: &mut gpui::VisualTestContext) {
    desk.update(cx, |desk, cx| {
        let input = desk.editor(id).unwrap().clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
    });
}

fn on_line(line: u32) -> PickedLines {
    PickedLines {
        path: "src/checkout.ts".into(),
        side: FindingSide::New,
        start: line,
        line,
        head: "head".into(),
        base: "base".into(),
    }
}

/// Write `text` on a line of the changes, and return the comment's id.
fn write(
    desk: &Entity<ReviewDesk>,
    line: u32,
    text: &str,
    cx: &mut gpui::VisualTestContext,
) -> String {
    desk.update_in(cx, |desk, window, cx| {
        desk.comment_on(on_line(line), window, cx);
        let id = desk.editors.last().unwrap().id.clone();
        let input = desk.editor(&id).unwrap().clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
        id
    })
}

#[gpui::test]
fn a_comment_is_kept_as_it_is_typed_and_is_there_on_the_next_visit(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (holder, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let open = holder.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        open.read_with(cx, |d, _| d.can_comment())
    });

    let id = write(&open, 4, "Round this", cx);
    assert!(open.read_with(cx, |desk, cx| desk.has_unsaved(cx)));
    until(cx, &runtime, |_| host.review().drafts.len() == 1);
    until(cx, &runtime, |cx| {
        open.read_with(cx, |desk, cx| !desk.has_unsaved(cx))
    });

    // The last words are typed just before the page goes away.
    retype(&open, &id, "Round this down", cx);
    drop(open);
    holder.update(cx, |holder, _| holder.0 = None);
    until(cx, &runtime, |_| {
        host.review().drafts[0].body == "Round this down"
    });

    let again = holder.update(cx, |holder, cx| {
        let desk = desk(&host, cx);
        holder.0 = Some(desk.clone());
        desk
    });
    until(cx, &runtime, |cx| {
        again.read_with(cx, |d, _| !d.placed().is_empty())
    });
    again.read_with(cx, |desk, cx| {
        let placed = &desk.placed()[0];
        assert_eq!((placed.line, placed.open), (4, false));
        assert_eq!(desk.text(&placed.id, cx), "Round this down");
        assert_eq!(desk.ready(cx).len(), 1);
    });
    assert!(host.posted.lock().unwrap().is_empty());
}

#[gpui::test]
fn a_double_press_posts_once_with_the_words_on_screen(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });

    write(&desk, 4, "Round this", cx);
    desk.update(cx, |desk, cx| {
        desk.pick(ReviewVerdict::RequestChanges, cx);
        let summary = desk.summary().clone();
        summary.update(cx, |input, cx| input.set_text("One thing", cx));
        // Before either was saved.
        desk.post(None, "head".into(), cx);
        desk.post(None, "head".into(), cx);
        assert!(desk.is_busy() && desk.is_sending(None));
        // Too late: the button said something else.
        desk.pick(ReviewVerdict::Approve, cx);
    });
    until(cx, &runtime, |cx| desk.read_with(cx, |d, _| !d.is_busy()));

    // The comment and the summary were saved first, so it names their revision.
    assert_eq!(
        *host.posted.lock().unwrap(),
        [ReviewSend::Review {
            verdict: ReviewVerdict::RequestChanges,
            revision: 2,
        }]
    );
    desk.read_with(cx, |desk, cx| {
        assert!(desk.placed().is_empty());
        assert_eq!(desk.summary().read(cx).text(), "");
        assert_eq!(desk.verdict(), ReviewVerdict::Comment);
        let finished = desk.last_sent(cx).map(|(verdict, _)| verdict);
        assert_eq!(finished, Some(ReviewVerdict::RequestChanges));
        assert_eq!(desk.notice(), None);
    });

    // A comment that couldn't go along doesn't hide that the rest was sent.
    host.change(|review| {
        review.drafts.push(ReviewDraft {
            id: "left".into(),
            body: "No place for this".into(),
            place: DraftPlace::Reply {
                thread_id: "gone".into(),
            },
            misplaced: true,
        });
    });
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, _| desk.misplaced().count() == 1)
    });
    desk.read_with(cx, |desk, cx| assert!(desk.last_sent(cx).is_some()));
}

#[gpui::test]
fn nothing_is_posted_when_the_words_on_screen_could_not_be_saved(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });

    *host.refuse.lock().unwrap() = Some("The disk is full.".into());
    let id = write(&desk, 4, "Round this", cx);
    desk.update(cx, |desk, cx| {
        desk.post(Some(id.clone()), "head".into(), cx)
    });
    until(cx, &runtime, |cx| desk.read_with(cx, |d, _| !d.is_busy()));

    assert!(host.posted.lock().unwrap().is_empty());
    desk.read_with(cx, |desk, cx| {
        assert_eq!(
            desk.notice(),
            Some(ReviewNotice::Said("The disk is full.".into()))
        );
        assert_eq!(desk.text(&id, cx), "Round this");
    });
}

#[gpui::test]
fn text_being_changed_here_outlives_a_comment_deleted_elsewhere(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    let id = write(&desk, 4, "Round this", cx);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| {
            !desk.has_unsaved(cx) && desk.review().unwrap().drafts.len() == 1
        })
    });

    retype(&desk, &id, "Round this down", cx);
    host.edit(ReviewEdit::Remove { id: id.clone() });
    until(cx, &runtime, |_| {
        let drafts = host.review().drafts;
        drafts.len() == 1 && drafts[0].id != id && drafts[0].body == "Round this down"
    });
}

#[gpui::test]
fn a_problem_stays_until_it_is_dismissed(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    let problem = ReviewProblem {
        kind: ReviewProblemKind::RateLimited,
        detail: None,
    };
    host.change(|review| review.problem = Some(problem.clone()));
    let shown = Some(ReviewNotice::Problem(problem));
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.notice() == shown)
    });
    desk.update(cx, |desk, cx| desk.dismiss(cx));
    assert_eq!(desk.read_with(cx, |desk, _| desk.notice()), None);
}

#[gpui::test]
fn a_file_marked_here_still_shows_what_github_says_later(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    let path = "src/checkout.ts".to_owned();
    desk.update(cx, |desk, cx| desk.set_viewed(path.clone(), true, cx));
    let shown = |cx: &mut gpui::VisualTestContext| desk.read_with(cx, |d, _| d.viewed(&path));
    // It shows at once, before the engine has answered.
    assert_eq!(shown(cx), Some(FileViewed::Viewed));
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.review().unwrap().revision == 1)
    });
    host.set_files(std::slice::from_ref(&path), FileViewed::Changed);
    until(cx, &runtime, |cx| shown(cx) == Some(FileViewed::Changed));
}

#[gpui::test]
fn every_refused_text_is_tried_again_when_the_review_is_sent(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    *host.refuse.lock().unwrap() = Some("The disk is full.".into());
    write(&desk, 4, "Round this", cx);
    write(&desk, 8, "And this", cx);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| {
            desk.notice().is_some() && desk.is_saved(cx) == Some(false)
        })
    });

    *host.refuse.lock().unwrap() = None;
    desk.update(cx, |desk, cx| desk.post(None, "head".into(), cx));
    until(cx, &runtime, |cx| desk.read_with(cx, |d, _| !d.is_busy()));
    // Both were saved before it went out.
    assert_eq!(
        *host.posted.lock().unwrap(),
        [ReviewSend::Review {
            verdict: ReviewVerdict::Comment,
            revision: 2,
        }]
    );
    assert_eq!(desk.read_with(cx, |desk, _| desk.notice()), None);
}

#[gpui::test]
fn why_one_text_was_refused_still_shows_after_another_was_saved(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    *host.refuse.lock().unwrap() = Some("The disk is full.".into());
    write(&desk, 4, "Round this", cx);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, _| desk.notice().is_some())
    });

    *host.refuse.lock().unwrap() = None;
    write(&desk, 8, "And this", cx);
    until(cx, &runtime, |_| host.review().drafts.len() == 1);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| desk.is_saved(cx) == Some(false))
    });
    assert_eq!(
        desk.read_with(cx, |desk, _| desk.notice()),
        Some(ReviewNotice::Said("The disk is full.".into()))
    );
}

#[gpui::test]
fn words_nobody_here_has_read_are_not_posted(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    write(&desk, 4, "Round this", cx);
    *host.meanwhile.lock().unwrap() = Some("Written elsewhere".into());
    desk.update(cx, |desk, cx| desk.post(None, "head".into(), cx));
    until(cx, &runtime, |cx| desk.read_with(cx, |d, _| !d.is_busy()));

    assert!(host.posted.lock().unwrap().is_empty());
    desk.read_with(cx, |desk, cx| {
        let changed = ReviewProblem {
            kind: ReviewProblemKind::Changed,
            detail: None,
        };
        assert_eq!(desk.notice(), Some(ReviewNotice::Problem(changed)));
        // It is on screen now, to be read.
        assert_eq!(desk.summary().read(cx).text(), "Written elsewhere");
    });
}

#[gpui::test]
fn an_open_text_shows_what_another_window_made_of_it(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    let id = write(&desk, 4, "Round this", cx);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| !desk.has_unsaved(cx))
    });
    let body = "Round this down".to_owned();
    host.edit(ReviewEdit::Text {
        id: id.clone(),
        body: body.clone(),
    });
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| {
            desk.editor(&id).unwrap().read(cx).text() == body
        })
    });
}

#[gpui::test]
fn text_without_a_place_left_is_still_kept(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    let id = write(&desk, 4, "Round this", cx);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| !desk.has_unsaved(cx))
    });
    host.change(|review| review.drafts[0].misplaced = true);
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, _| desk.misplaced().count() == 1)
    });

    retype(&desk, &id, "Round this down", cx);
    host.edit(ReviewEdit::Remove { id: id.clone() });
    until(cx, &runtime, |_| {
        let drafts = host.review().drafts;
        drafts.len() == 1 && drafts[0].id != id
    });
    let draft = host.review().drafts.remove(0);
    assert_eq!(
        (draft.body.as_str(), draft.misplaced),
        ("Round this down", true)
    );
    let DraftPlace::Lines(lines) = draft.place else {
        panic!("it was on a line");
    };
    assert_eq!((lines.line, lines.head_ref_oid.as_str()), (4, "head"));
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |desk, cx| {
            desk.misplaced().count() == 1 && desk.ready(cx).is_empty()
        })
    });
}

#[gpui::test]
fn what_is_being_written_goes_on_over_a_new_connection(cx: &mut TestAppContext) {
    let runtime = fixture::runtime();
    let _guard = runtime.enter();
    fixture::init(cx);
    let host = Host::new();
    let (desk, cx) = cx.add_window_view(|_, cx| Holder(Some(desk(&host, cx))));
    let desk = desk.read_with(cx, |holder, _| holder.0.clone().unwrap());
    until(cx, &runtime, |cx| {
        desk.read_with(cx, |d, _| d.can_comment())
    });
    let id = write(&desk, 4, "Round this", cx);
    let state = cx.update(|_, cx| connected(&host, cx));
    desk.update(cx, |desk, cx| desk.rebind(state, cx));
    desk.read_with(cx, |desk, cx| {
        assert_eq!(desk.editor(&id).unwrap().read(cx).text(), "Round this");
    });
    until(cx, &runtime, |_| {
        let drafts = host.review().drafts;
        drafts.len() == 1 && drafts[0].body == "Round this"
    });
}
