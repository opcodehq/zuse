//! Shared metadata-only Git subscription. Views hold leases; the last lease
//! dropping cancels the RPC. Cached sources never own their consuming views.
use std::{collections::HashMap, time::Duration};

use gpui::{App, Context, Entity, Global, SharedString, Task, WeakEntity, prelude::*};
use zuse_protocol::{CheckoutGitStatus, GitFileState, GitFileStatus, WatchWorkspaceFilesRequest};
use zuse_rpc::{RpcError, methods};

use super::{
    FilesSurface,
    client::{FilesRequestContext, request_params},
    model::parent_path,
    stream_health::{NOTICE_AFTER, StreamHealth},
};
use crate::{state::EngineHandle, theme::Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DecorationKind {
    Untracked,
    Added,
    Modified,
    Renamed,
    Deleted,
    Conflict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Decoration {
    kind: DecorationKind,
}

impl Decoration {
    /// Whether git has a version of this file to compare against: anything
    /// but a file git has never seen.
    pub(super) fn has_history(self) -> bool {
        self.kind != DecorationKind::Untracked
    }

    pub(super) fn color(self, theme: &Theme) -> gpui::Hsla {
        match self.kind {
            DecorationKind::Untracked | DecorationKind::Added => theme.success,
            DecorationKind::Modified => theme.warning,
            DecorationKind::Renamed => theme.accent,
            DecorationKind::Deleted | DecorationKind::Conflict => theme.danger,
        }
    }
}

fn decoration(file: &GitFileStatus) -> Decoration {
    use GitFileState::*;
    let states = [file.index, file.worktree];
    let conflict = states.contains(&Unmerged)
        || matches!(
            (file.index, file.worktree),
            (Added, Added) | (Deleted, Deleted)
        );
    let kind = if conflict {
        DecorationKind::Conflict
    } else if states.contains(&Deleted) && states.contains(&Untracked) {
        DecorationKind::Modified
    } else if states.contains(&Deleted) {
        DecorationKind::Deleted
    } else if states.iter().any(|s| matches!(s, Renamed | Copied)) {
        DecorationKind::Renamed
    } else if states.iter().any(|s| matches!(s, Modified | TypeChanged)) {
        DecorationKind::Modified
    } else if states.contains(&Untracked) {
        DecorationKind::Untracked
    } else {
        DecorationKind::Added
    };
    Decoration { kind }
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

#[derive(Default, PartialEq, Eq)]
struct Decorations {
    files: HashMap<String, Decoration>,
    directories: HashMap<String, Decoration>,
}

impl Decorations {
    fn from_snapshot(snapshot: &CheckoutGitStatus) -> Self {
        let mut result = Self::default();
        if !snapshot.complete {
            return result;
        }
        for file in &snapshot.files {
            if !valid_path(&file.path) {
                continue;
            }
            let value = decoration(file);
            result.files.insert(file.path.clone(), value);
            for path in std::iter::once(file.path.as_str()).chain(file.old_path.as_deref()) {
                if !valid_path(path) {
                    continue;
                }
                let mut parent = parent_path(path);
                while let Some(path) = parent {
                    let entry = result.directories.entry(path.clone()).or_insert(value);
                    entry.kind = entry.kind.max(value.kind);
                    parent = parent_path(&path);
                }
            }
        }
        result
    }
}

const UNAVAILABLE: &str = "Git status unavailable";
const INCOMPLETE: &str = "Git status unavailable or incomplete";

#[derive(Default)]
struct StatusCache(Vec<WeakEntity<GitStatusSource>>);
impl Global for StatusCache {}

pub(super) struct GitStatusSource {
    engine: EngineHandle,
    context: FilesRequestContext,
    device_id: String,
    decorations: Decorations,
    had_status: bool,
    health: StreamHealth,
    notice_task: Option<Task<()>>,
    _task: Task<()>,
}

impl GitStatusSource {
    /// A reconnect keeps the engine and its client, so the source and its colours stay.
    fn matches(&self, engine: &EngineHandle, context: &FilesRequestContext, device: &str) -> bool {
        self.engine.same_engine(engine)
            && self.device_id == device
            && self.context.target_device_id == context.target_device_id
            && match (&self.context.checkout_id, &context.checkout_id) {
                (Some(a), Some(b)) => a == b,
                (None, None) => self.context.cwd == context.cwd,
                _ => false,
            }
    }

    fn apply(
        &mut self,
        snapshot: Option<CheckoutGitStatus>,
        decorations: Decorations,
        cx: &mut Context<Self>,
    ) {
        match snapshot.filter(|s| accepts(&self.context, &self.device_id, s)) {
            Some(snapshot) if !snapshot.complete => {
                self.had_status = true;
                self.missing(INCOMPLETE, cx);
            }
            // A plain folder never has a status; only one that had can lose it.
            None if self.had_status => self.missing(UNAVAILABLE, cx),
            snapshot => {
                self.had_status = snapshot.is_some();
                let recovered = self.health.received(cx.background_executor().now());
                if recovered || self.decorations != decorations {
                    self.decorations = decorations;
                    cx.notify();
                }
            }
        }
    }

    /// The stream ended or has no usable status. Colours stay through a short gap; a
    /// lasting one clears them and says so.
    fn missing(&mut self, reason: &'static str, cx: &mut Context<Self>) {
        let newly_down = !self.health.is_down();
        if self
            .health
            .missing(reason.into(), cx.background_executor().now())
        {
            cx.notify();
        }
        if newly_down {
            self.notice_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_AFTER).await;
                let _ = this.update(cx, |source, cx| {
                    if source.health.reveal(cx.background_executor().now()) {
                        source.decorations = Decorations::default();
                        cx.notify();
                    }
                });
            }));
        }
    }

    /// Returns the wait before the next attempt.
    fn interrupted(&mut self, cx: &mut Context<Self>) -> Duration {
        self.missing(UNAVAILABLE, cx);
        self.health
            .failed(UNAVAILABLE.into(), cx.background_executor().now())
    }

    fn acquire(
        engine: EngineHandle,
        context: FilesRequestContext,
        device: String,
        cx: &mut App,
    ) -> Entity<Self> {
        if !cx.has_global::<StatusCache>() {
            cx.set_global(StatusCache::default());
        }
        let cache = cx.global_mut::<StatusCache>();
        cache.0.retain(|source| source.upgrade().is_some());
        let candidates = cache.0.clone();
        for source in candidates.into_iter().filter_map(|source| source.upgrade()) {
            if source.read(cx).matches(&engine, &context, &device) {
                return source;
            }
        }
        let source = cx.new(|cx: &mut Context<Self>| {
            let connection = engine.clone();
            let params = request_params(
                &WatchWorkspaceFilesRequest {
                    target: context.target.clone(),
                },
                context.target_device_id.as_deref(),
            )
            .expect("Git status request is serializable");
            let task = cx.spawn(async move |this, cx| {
                loop {
                    match connection
                        .client()
                        .subscribe_checked(methods::WATCH_WORKSPACE_GIT_STATUS, params.clone())
                        .await
                    {
                        Ok(mut receiver) => {
                            while let Some(value) = receiver.recv().await {
                                let (snapshot, decorations) = cx
                                    .background_executor()
                                    .spawn(async move {
                                        let snapshot =
                                            serde_json::from_value::<
                                                zuse_protocol::WorkspaceGitStatusFrame,
                                            >(value)
                                            .ok()
                                            .and_then(|frame| frame.status);
                                        let decorations = snapshot
                                            .as_ref()
                                            .map(Decorations::from_snapshot)
                                            .unwrap_or_default();
                                        (snapshot, decorations)
                                    })
                                    .await;
                                if this
                                    .update(cx, |source, cx| {
                                        source.apply(snapshot, decorations, cx)
                                    })
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                        // Older peers still browse normally, without decorations.
                        Err(error)
                            if matches!(error, RpcError::UnknownMethod(_))
                                || error.to_string().starts_with("unknown method:") =>
                        {
                            return;
                        }
                        Err(_) => {}
                    }
                    let Ok(wait) = this.update(cx, |source, cx| source.interrupted(cx)) else {
                        return;
                    };
                    if connection
                        .wait_to_reopen(wait, &cx.background_executor().clone())
                        .await
                        && this
                            .update(cx, |source, _| source.health.reconnected())
                            .is_err()
                    {
                        return;
                    }
                }
            });
            Self {
                engine,
                context,
                device_id: device,
                decorations: Decorations::default(),
                had_status: false,
                health: Default::default(),
                notice_task: None,
                _task: task,
            }
        });
        cx.global_mut::<StatusCache>().0.push(source.downgrade());
        source
    }
}

impl FilesSurface {
    pub(super) fn git_status_notice(&self, cx: &App) -> Option<SharedString> {
        self.git_status.as_ref()?.read(cx).health.notice()
    }

    pub(crate) fn release_git_status(&mut self) {
        self.git_status_subscription = None;
        self.git_status = None;
    }

    pub(crate) fn ensure_git_status(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.presentation.is_editor() {
            return;
        }
        let Some(mut context) = self.request_context.clone() else {
            return;
        };
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            let had_source = self.git_status.is_some();
            self.release_git_status();
            if had_source {
                cx.notify();
            }
            return;
        };
        let Some(chat) = state.chats.iter().find(|chat| chat.id == self.chat_id) else {
            return;
        };
        let Some(space) = &chat.space_id else {
            let had_source = self.git_status.is_some();
            self.release_git_status();
            if had_source {
                cx.notify();
            }
            return;
        };
        let device = chat.device_id.clone();
        // A shared source must survive the first consuming chat disappearing.
        context.target = zuse_protocol::WorkspaceTarget {
            chat_id: None,
            space_id: Some(space.clone()),
            checkout_path: Some(context.cwd.clone()),
        };
        if self
            .git_status
            .as_ref()
            .is_some_and(|source| source.read(cx).matches(&engine, &context, &device))
        {
            return;
        }
        self.release_git_status();
        let source = GitStatusSource::acquire(engine, context, device, cx);
        self.git_status_subscription = Some(cx.observe(&source, |_, _, cx| cx.notify()));
        self.git_status = Some(source);
        cx.notify();
    }

    pub(super) fn git_decoration(
        &self,
        path: &str,
        directory: bool,
        cx: &App,
    ) -> Option<Decoration> {
        let source = self.git_status.as_ref()?.read(cx);
        if directory {
            source.decorations.directories.get(path).copied()
        } else {
            source.decorations.files.get(path).copied()
        }
    }
}

fn accepts(context: &FilesRequestContext, device: &str, snapshot: &CheckoutGitStatus) -> bool {
    snapshot.device_id == device
        && context
            .checkout_id
            .as_ref()
            .is_none_or(|id| *id == snapshot.checkout_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::watch_retry_tests::{RemoteComputer, pump, runtime};
    use gpui::TestAppContext;
    use serde_json::json;

    fn status(complete: bool) -> serde_json::Value {
        let files = json!([{ "path": "a.txt", "oldPath": null, "index": "unchanged", "worktree": "modified" }]);
        json!({ "status": {
            "deviceId": "dev", "checkoutId": "checkout", "revision": "1", "complete": complete,
            "files": if complete { files } else { json!([]) },
        }})
    }

    #[gpui::test]
    fn colours_stay_through_a_reconnect_and_a_passing_gap(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (mut computer, engine) = RemoteComputer::new();
        let context = FilesRequestContext {
            profile_id: None,
            target: zuse_protocol::WorkspaceTarget {
                chat_id: None,
                space_id: Some("space".into()),
                checkout_path: Some("/work".into()),
            },
            target_device_id: None,
            remote_host: true,
            cwd: "/work".into(),
            checkout_id: Some("checkout".into()),
        };
        let source =
            cx.update(|cx| GitStatusSource::acquire(engine, context.clone(), "dev".into(), cx));
        let watch = |computer: &mut RemoteComputer| {
            computer
                .requests(methods::WATCH_WORKSPACE_GIT_STATUS)
                .pop()
                .expect("a Git status watch")
        };
        // Whether a.txt has its colour, and the notice.
        let shows = |cx: &mut TestAppContext| {
            pump(&runtime, cx);
            source.read_with(cx, |source, _| {
                let coloured = source.decorations.files.contains_key("a.txt");
                (coloured, source.health.notice())
            })
        };

        pump(&runtime, cx);
        let first = watch(&mut computer);
        computer.rpc.item(first, status(true));
        assert_eq!(shows(cx), (true, None));

        // The engine comes back on another connection; the same source follows it.
        computer.lose();
        computer.rpc.end(first);
        pump(&runtime, cx);
        let engine = computer.restore();
        let same = cx.update(|cx| GitStatusSource::acquire(engine, context, "dev".into(), cx));
        assert_eq!(same, source);
        assert_eq!(shows(cx), (true, None));
        let second = watch(&mut computer);

        // A restarted engine has no status yet, and a huge untracked folder cuts it short.
        for gap in [json!({ "status": null }), status(false)] {
            computer.rpc.item(second, gap);
            assert_eq!(shows(cx), (true, None));
            cx.executor().advance_clock(NOTICE_AFTER / 2);
            computer.rpc.item(second, status(true));
            assert_eq!(shows(cx), (true, None));
        }

        computer.rpc.item(second, status(false));
        pump(&runtime, cx);
        cx.executor().advance_clock(NOTICE_AFTER);
        assert_eq!(shows(cx), (false, Some(INCOMPLETE.into())));
        computer.rpc.item(second, status(true));
        assert_eq!(shows(cx), (true, None));
    }
}
