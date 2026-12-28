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
                ..
            } => review.drafts.push(ReviewDraft {
                id,
                body,
                place: DraftPlace::Lines(DraftLines {
                    path,
                    side,
                    start_line,
                    line,
                    code: String::new(),
                }),
                misplaced: false,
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
        self.posted.lock().unwrap().push(what);
        self.change(|review| {
            review.drafts.clear();
            review.summary.clear();
            review.sent = Some(SentReview {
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
    let state = fixture::state(cx, None);
    state.update(cx, |state, _| {
        let client = zuse_rpc::memory_client(host.clone());
        let engine = EngineHandle::from_test_client(client);
        state.set_test_engine(engine.with_test_capabilities(&[CAPABILITY]));
    });
    cx.new(|cx| ReviewDesk::new(state, URL.into(), None, cx))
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
    open.update(cx, |desk, cx| {
        let input = desk.editor(&id).unwrap().clone();
        input.update(cx, |input, cx| input.set_text("Round this down", cx));
    });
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
        desk.verdict = ReviewVerdict::RequestChanges;
        let summary = desk.summary().clone();
        summary.update(cx, |input, cx| input.set_text("One thing", cx));
        // Before either was saved.
        desk.post(None, "head".into(), cx);
        desk.post(None, "head".into(), cx);
        assert!(desk.is_busy() && desk.is_sending(None));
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
        assert_eq!(desk.verdict, ReviewVerdict::Comment);
        assert_eq!(desk.notice(), None);
    });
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

    desk.update(cx, |desk, cx| {
        let input = desk.editor(&id).unwrap().clone();
        input.update(cx, |input, cx| input.set_text("Round this down", cx));
    });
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
