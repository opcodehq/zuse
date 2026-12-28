use super::*;
use gpui::TestAppContext;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use zuse_rpc::{RpcReply, RpcService};

/// A computer that runs one agent and says that stopping it ends its run.
#[derive(Default)]
struct Computer {
    calls: Mutex<Vec<(String, Value)>>,
    /// An engine from before this page.
    old: bool,
}

#[async_trait::async_trait]
impl RpcService for Computer {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        self.calls
            .lock()
            .unwrap()
            .push((method.into(), params.clone()));
        if self.old {
            return Err(RpcError::UnknownMethod(method.into()));
        }
        match method {
            methods::RUNNING_NOW => RpcReply::value(&json!({
                "measuredAt": "2026-01-01T00:00:00Z", "processors": 8,
                "memoryTotalBytes": 32_000_000_000_u64,
                "items": [
                    {"id": "zuse", "kind": "zuse", "name": "Zuse", "cpu": 1.0, "memoryBytes": 5},
                    {"id": "agent:c", "kind": "agent", "agent": "codex", "name": "Codex", "cpu": 90.0,
                     "memoryBytes": 5, "chat": {"id": "c", "title": "Fix the login"}},
                    {"id": "later:1", "kind": "somethingLater", "name": "New", "cpu": 0.0, "memoryBytes": 0},
                ],
            })),
            methods::RECENT_ERRORS => RpcReply::value(&json!([
                {"at": "2026-01-01T00:00:00Z", "chat": {"id": "c", "title": null}, "message": "Overloaded"},
            ])),
            methods::STOP_RUNNING if params["confirmed"] == true => {
                RpcReply::value(&Stopped::Stopped)
            }
            methods::STOP_RUNNING => RpcReply::value(&Stopped::EndsRun),
            _ => RpcReply::value(&json!({
                "version": "1.0.0", "os": "linux", "arch": "x86_64",
                "checks": [
                    {"id": "git", "status": "fine", "title": "Git", "detail": "2.50"},
                    {"id": "disk-space", "status": "problem", "title": "Disk space",
                     "detail": "0.4 GB free", "fix": "Free up some space."},
                ],
            })),
        }
    }
}

impl Computer {
    fn count(&self, method: &str) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|(name, _)| name == method).count()
    }
}

struct Host {
    page: Entity<DiagnosticsPage>,
    shown: bool,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .children(self.shown.then(|| self.page.clone()))
    }
}

fn open(
    computer: &Arc<Computer>,
    cx: &mut TestAppContext,
) -> (tokio::runtime::Runtime, gpui::WindowHandle<Host>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let engine = {
        let _guard = runtime.enter();
        crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(computer.clone()))
    };
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        crate::settings::init(Default::default(), dir.path(), cx);
        gpui_base::init(cx);
        cx.set_global(Theme::default());
    });
    let window = cx.add_window(|_, cx| {
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state
        });
        Host {
            page: cx.new(|cx| DiagnosticsPage::new(state, cx)),
            shown: true,
        }
    });
    (runtime, window)
}

/// The computer answers on another thread: wait for what it leads to.
fn until(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what}");
}

fn page<T>(
    window: &gpui::WindowHandle<Host>,
    cx: &mut TestAppContext,
    act: impl FnOnce(&mut DiagnosticsPage, &mut Context<DiagnosticsPage>) -> T,
) -> T {
    window
        .update(cx, |host, _, cx| host.page.update(cx, act))
        .unwrap()
}

#[gpui::test]
fn it_measures_only_while_it_is_on_screen(cx: &mut TestAppContext) {
    let computer = Arc::new(Computer::default());
    let (_runtime, window) = open(&computer, cx);
    until(cx, "the first measurement", |cx| {
        page(&window, cx, |page, _| page.running.ready().is_some())
    });
    page(&window, cx, |page, _| {
        assert_eq!(page.charts.cpu("agent:c").peak, 90.0);
        assert_eq!(page.errors[0].message, "Overloaded");
        assert_eq!(page.running.ready().unwrap().items[2].kind, Kind::Other);
    });
    cx.executor().advance_clock(PACE);
    until(cx, "a second measurement", |_| {
        computer.count(methods::RUNNING_NOW) == 2
    });
    assert_eq!(computer.count(methods::RECENT_ERRORS), 1);

    window
        .update(cx, |host, _, cx| {
            host.shown = false;
            cx.notify();
        })
        .unwrap();
    until(cx, "the watch ends", |cx| {
        cx.executor().advance_clock(PACE);
        page(&window, cx, |page, _| page.watch.is_none())
    });
    let measured = computer.count(methods::RUNNING_NOW);
    for _ in 0..5 {
        cx.executor().advance_clock(PACE);
        cx.run_until_parked();
    }
    assert_eq!(computer.count(methods::RUNNING_NOW), measured);

    window
        .update(cx, |host, _, cx| {
            host.shown = true;
            cx.notify();
        })
        .unwrap();
    until(cx, "it measures again", |_| {
        computer.count(methods::RUNNING_NOW) > measured
    });
}

#[gpui::test]
fn ending_a_run_waits_for_the_answer(cx: &mut TestAppContext) {
    let computer = Arc::new(Computer::default());
    let (_runtime, window) = open(&computer, cx);
    let stop = |page: &mut DiagnosticsPage, cx: &mut Context<DiagnosticsPage>| {
        page.stop("agent:c".into(), "Codex".into(), false, cx);
    };
    page(&window, cx, stop);
    until(cx, "the question", |cx| {
        page(&window, cx, |page, _| page.asked.is_some())
    });
    // No is no.
    assert!(page(&window, cx, |page, cx| page.dismiss_on_escape(cx)));
    assert!(!page(&window, cx, |page, cx| page.dismiss_on_escape(cx)));
    cx.run_until_parked();
    assert_eq!(computer.count(methods::STOP_RUNNING), 1);

    page(&window, cx, stop);
    until(cx, "the question again", |cx| {
        page(&window, cx, |page, _| page.asked.is_some())
    });
    page(&window, cx, |page, cx| page.confirmed(cx));
    until(cx, "the stop", |_| {
        computer.count(methods::STOP_RUNNING) == 3
    });
    let calls = computer.calls.lock().unwrap();
    let last = calls
        .iter()
        .rfind(|(name, _)| name == methods::STOP_RUNNING);
    assert_eq!(last.unwrap().1, json!({"id": "agent:c", "confirmed": true}));
}

#[gpui::test]
fn an_older_engine_is_asked_to_update(cx: &mut TestAppContext) {
    let computer = Arc::new(Computer {
        old: true,
        ..Default::default()
    });
    let (_runtime, window) = open(&computer, cx);
    until(cx, "the answer", |cx| {
        page(&window, cx, |page, _| {
            matches!(&page.running, Loadable::Error(text) if text.contains("Update Zuse"))
                && matches!(&page.checks, Loadable::Error(_))
        })
    });
}

#[test]
fn the_copied_report_has_a_line_for_each_check() {
    let report: Report = serde_json::from_value(json!({
        "version": "1.0.0", "os": "linux", "arch": "x86_64",
        "checks": [
            {"id": "git", "status": "fine", "title": "Git", "detail": "2.50"},
            {"id": "disk-space", "status": "problem", "title": "Disk space",
             "detail": "0.4 GB free", "fix": "Free up some space."},
        ],
    }))
    .unwrap();
    assert_eq!(
        plain(&report),
        "Zuse 1.0.0 (linux x86_64)\n✓ Git: 2.50\n✗ Disk space: 0.4 GB free (Free up some space.)"
    );
}
