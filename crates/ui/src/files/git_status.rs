//! Shared metadata-only Git subscription. Views hold leases; the last lease
//! dropping cancels the RPC. Cached sources never own their consuming views.
use std::{collections::HashMap, time::Duration};

use gpui::{App, Context, Entity, Global, Task, WeakEntity, prelude::*};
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

#[derive(Default)]
struct StatusCache(Vec<WeakEntity<GitStatusSource>>);
impl Global for StatusCache {}

pub(super) struct GitStatusSource {
    engine: EngineHandle,
    context: FilesRequestContext,
    device_id: String,
    decorations: Decorations,
    revision: Option<String>,
    notice: Option<&'static str>,
    health: StreamHealth,
    notice_task: Option<Task<()>>,
    _task: Task<()>,
}

impl GitStatusSource {
    fn matches(&self, engine: &EngineHandle, context: &FilesRequestContext, device: &str) -> bool {
        self.engine.same_connection(engine)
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
        mut decorations: Decorations,
        cx: &mut Context<Self>,
    ) {
        let snapshot = snapshot.filter(|s| accepts(&self.context, &self.device_id, s));
        if snapshot.is_none() {
            decorations = Decorations::default();
        }
        let revision = snapshot.as_ref().map(|s| s.revision.clone());
        let notice = match &snapshot {
            Some(snapshot) if !snapshot.complete => Some("Git status unavailable or incomplete"),
            Some(_) => None,
            None if self.revision.is_some() || self.notice.is_some() => Some(UNAVAILABLE),
            None => None,
        };
        if revision == self.revision && notice == self.notice {
            return;
        }
        self.revision = revision;
        if self.decorations != decorations || self.notice != notice {
            self.decorations = decorations;
            self.notice = notice;
            cx.notify();
        }
    }

    /// The stream ended. Colours stay through a quick reconnect; a lasting break
    /// clears them and says so. Returns the wait before the next attempt.
    fn interrupted(&mut self, cx: &mut Context<Self>) -> Duration {
        let newly_down = !self.health.is_down();
        let wait = self
            .health
            .failed(UNAVAILABLE.into(), cx.background_executor().now());
        if newly_down {
            self.notice_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_AFTER).await;
                let _ = this.update(cx, |source, cx| {
                    if source.health.reveal(cx.background_executor().now()) {
                        source.apply(None, Decorations::default(), cx);
                        source.notice = Some(UNAVAILABLE);
                        cx.notify();
                    }
                });
            }));
        }
        wait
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
                                        source.health.received(cx.background_executor().now());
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
                    cx.background_executor().timer(wait).await;
                }
            });
            Self {
                engine,
                context,
                device_id: device,
                decorations: Decorations::default(),
                revision: None,
                notice: None,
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
    pub(super) fn git_status_notice(&self, cx: &App) -> Option<&'static str> {
        self.git_status.as_ref()?.read(cx).notice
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
