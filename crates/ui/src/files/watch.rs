use std::{collections::HashSet, time::Duration};

use futures::StreamExt as _;
use gpui::Context;
use zuse_protocol::{WorkspaceFileChangeKind, WorkspaceFileChanges};

use super::{
    FilesEvent, FilesSurface, client::WorkspaceFilesClient, model::parent_path,
    stream_health::NOTICE_AFTER,
};

impl FilesSurface {
    pub(super) fn ensure_watch(&mut self, cx: &mut Context<Self>) {
        if !self.active || self.watch_task.is_some() {
            return;
        }
        let Some(context) = self.request_context.clone() else {
            return;
        };
        if self.state.read(cx).engine().is_none() {
            return;
        }
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                // Each attempt takes the current connection: a replaced one never recovers.
                let Ok(engine) =
                    this.update(cx, |surface, cx| surface.state.read(cx).engine().cloned())
                else {
                    return;
                };
                let subscription = match engine.clone() {
                    Some(engine) => WorkspaceFilesClient::new(engine, context.clone())
                        .watch()
                        .await
                        .map_err(|error| error.to_string()),
                    None => Err("Workspace service is still starting.".into()),
                };
                let reason = match subscription {
                    Ok(mut frames) => {
                        while let Some(value) = frames.next().await {
                            if this
                                .update(cx, |surface, cx| surface.receive_watch_frame(value, cx))
                                .is_err()
                            {
                                return;
                            }
                        }
                        "File updates interrupted — retrying".into()
                    }
                    Err(reason) => reason,
                };
                let Ok(wait) = this.update(cx, |surface, cx| surface.watch_failed(reason, cx))
                else {
                    return;
                };
                let executor = cx.background_executor().clone();
                let reconnected = match engine {
                    Some(engine) => engine.wait_to_reopen(wait, &executor).await,
                    None => {
                        executor.timer(wait).await;
                        false
                    }
                };
                if reconnected
                    && this
                        .update(cx, |surface, _| surface.watch_health.reconnected())
                        .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(super) fn stop_watch(&mut self) {
        self.watch_task = None;
        self.watch_notice_task = None;
        self.watch_health = Default::default();
        self.watch_sequence = None;
    }

    fn receive_watch_frame(&mut self, value: serde_json::Value, cx: &mut Context<Self>) {
        match serde_json::from_value::<WorkspaceFileChanges>(value) {
            Ok(frame) => {
                if self.watch_health.received(cx.background_executor().now()) {
                    cx.notify();
                }
                self.apply_workspace_changes(frame, cx);
            }
            Err(error) => {
                self.watch_failed(format!("File updates could not be decoded: {error}"), cx);
            }
        }
    }

    /// Returns the wait before the next attempt. The row above the tree appears
    /// only when updates stay away; a quick reconnect changes nothing on screen.
    fn watch_failed(&mut self, reason: String, cx: &mut Context<Self>) -> Duration {
        let newly_down = !self.watch_health.is_down();
        let wait = self
            .watch_health
            .failed(reason.into(), cx.background_executor().now());
        if newly_down {
            self.watch_notice_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_AFTER).await;
                let _ = this.update(cx, |surface, cx| {
                    if surface.watch_health.reveal(cx.background_executor().now()) {
                        cx.notify();
                    }
                });
            }));
        } else if self.watch_health.notice().is_some() {
            cx.notify();
        }
        wait
    }

    pub(super) fn apply_workspace_changes(
        &mut self,
        mut frame: WorkspaceFileChanges,
        cx: &mut Context<Self>,
    ) {
        if self.pending_mutation.is_some() {
            // Defer affected events; unrelated changes still flow through. Keep
            // sequence accounting on the live stream, not the deferred fragments.
            let intent = self.pending_mutation.as_ref().unwrap();
            let (affected, independent): (Vec<_>, Vec<_>) =
                frame.changes.into_iter().partition(|change| {
                    intent.affects(&change.path)
                        || change
                            .old_path
                            .as_deref()
                            .is_some_and(|old| intent.affects(old))
                });
            if !affected.is_empty() || frame.resync_required {
                self.deferred_file_changes.push(WorkspaceFileChanges {
                    sequence: frame.sequence,
                    resync_required: frame.resync_required,
                    changes: affected,
                });
            }
            frame.changes = independent;
            frame.resync_required = false;
        }

        let gap = self.pending_mutation.is_none()
            && sequence_needs_resync(self.watch_sequence, frame.sequence);
        tracing::trace!(
            sequence = frame.sequence,
            previous_sequence = ?self.watch_sequence,
            resync_required = frame.resync_required,
            gap,
            change_count = frame.changes.len(),
            "workspace file changes received by UI"
        );
        self.watch_sequence = Some(frame.sequence);
        if frame.resync_required || gap {
            self.invalidate_markdown_images(None, cx);
            self.refresh(cx);
            self.reconcile_open_documents(cx);
            return;
        }

        let mut parents = HashSet::new();
        for change in frame.changes {
            if change.operation_id.is_some() {
                self.apply_semantic_mutation(&change, None, false, cx);
                if let Some(parent) = parent_path(&change.path) {
                    parents.insert(parent);
                }
                if let Some(old) = change.old_path.as_deref().and_then(parent_path) {
                    parents.insert(old);
                }
                continue;
            }
            self.invalidate_markdown_images(Some(&change.path), cx);
            if let Some(old_path) = &change.old_path {
                self.invalidate_markdown_images(Some(old_path), cx);
            }
            match change.kind {
                WorkspaceFileChangeKind::Created => {
                    self.reconcile_created_documents(&change.path, cx);
                    if let Some(parent) = parent_path(&change.path) {
                        parents.insert(parent);
                    }
                    // A folder that was replaced has new contents under the same name.
                    parents.insert(change.path);
                }
                WorkspaceFileChangeKind::Modified => {
                    // Saves (including atomic replacement) change the metadata
                    // revision used by move/delete, even when the name is unchanged.
                    if let Some(parent) = parent_path(&change.path) {
                        parents.insert(parent);
                    }
                    self.reconcile_document(change.path, cx);
                }
                WorkspaceFileChangeKind::Removed => {
                    // The next listing drops the row. Until then the file may be back:
                    // tools often replace one by deleting and writing it again.
                    self.mark_document_deleted(&change.path, cx);
                    if let Some(parent) = parent_path(&change.path) {
                        parents.insert(parent);
                    }
                }
                WorkspaceFileChangeKind::Renamed => {
                    if let Some(old_path) = change.old_path {
                        self.tree.relocate_subtree(&old_path, &change.path, None);
                        for (old_path, new_path) in
                            self.rename_documents(&old_path, change.path.clone(), cx)
                        {
                            cx.emit(FilesEvent::FileRenamed { old_path, new_path });
                        }
                        if let Some(parent) = parent_path(&old_path) {
                            parents.insert(parent);
                        }
                    }
                    // Atomic replacement tools can report a temporary file being
                    // renamed over an already-open destination document.
                    self.reconcile_created_documents(&change.path, cx);
                    if let Some(parent) = parent_path(&change.path) {
                        parents.insert(parent);
                    }
                }
            }
        }

        if self.presentation.is_editor() {
            cx.notify();
            return;
        }
        for parent in &parents {
            self.tree.invalidate_directory(parent);
        }
        let reload = parents
            .into_iter()
            .filter(|parent| self.tree.is_expanded(parent))
            .collect::<Vec<_>>();
        self.sync_tree_list();
        for parent in reload {
            self.load_directory(parent, None, cx);
        }
        cx.notify();
    }
}

pub(super) fn sequence_needs_resync(previous: Option<u64>, next: u64) -> bool {
    previous.is_some_and(|previous| next != previous.saturating_add(1))
}

#[cfg(test)]
mod tests {
    use super::super::test_support::entry;
    use super::*;
    use crate::state::watch_retry_tests::{RemoteComputer, pump, runtime};
    use gpui::TestAppContext;
    use serde_json::json;

    #[gpui::test]
    fn the_notice_waits_out_a_short_interruption(cx: &mut TestAppContext) {
        let (files, cx) = super::super::test_support::setup(cx);
        let frame = json!({ "sequence": 0, "resyncRequired": false, "changes": [] });
        let fail = |cx: &mut gpui::VisualTestContext, reason: &str| {
            files.update(cx, |files, cx| files.watch_failed(reason.into(), cx));
        };
        let notice = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            files.read_with(cx, |files, _| files.watch_health.notice())
        };

        fail(cx, "ended");
        cx.executor().advance_clock(NOTICE_AFTER / 2);
        files.update(cx, |files, cx| files.receive_watch_frame(frame.clone(), cx));
        cx.executor().advance_clock(NOTICE_AFTER);
        assert_eq!(notice(cx), None);

        fail(cx, "ended");
        fail(cx, "Thread not found.");
        assert_eq!(notice(cx), None);
        cx.executor().advance_clock(NOTICE_AFTER);
        assert_eq!(notice(cx), Some("Thread not found.".into()));
        files.update(cx, |files, cx| files.receive_watch_frame(frame, cx));
        assert_eq!(notice(cx), None);
    }

    #[gpui::test]
    fn updates_resume_as_soon_as_a_long_lost_computer_returns(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (files, cx) = super::super::test_support::setup(cx);
        let (mut computer, engine) = RemoteComputer::new();
        let state = files.read_with(cx, |files, _| files.state().clone());
        state.update(cx, |state, cx| state.attach_engine(engine, cx));
        files.update(cx, |files, cx| files.ensure_watch(cx));
        pump(&runtime, cx);
        let frame = json!({ "sequence": 0, "resyncRequired": true, "changes": [] });
        let notice = |cx: &mut gpui::VisualTestContext| {
            pump(&runtime, cx);
            files.read_with(cx, |files, _| files.watch_health.notice())
        };
        let watches = |computer: &mut RemoteComputer| {
            computer.requests(zuse_rpc::methods::WATCH_WORKSPACE_FILES)
        };
        let first = watches(&mut computer)[0];
        computer.rpc.item(first, frame.clone());
        assert_eq!(notice(cx), None);

        computer.lose();
        computer.rpc.end(first);
        for _ in 0..70 {
            pump(&runtime, cx);
            for id in watches(&mut computer) {
                computer.rpc.reply(zuse_rpc::ServerFrame {
                    id,
                    err: Some("reconnecting".into()),
                    ..Default::default()
                });
            }
            pump(&runtime, cx);
            cx.executor().advance_clock(Duration::from_millis(500));
        }
        assert!(notice(cx).is_some_and(|notice| notice.contains("reconnecting")));
        for id in watches(&mut computer) {
            computer.rpc.end(id);
        }
        pump(&runtime, cx);

        // No time passes between its return and the new stream.
        computer.restore();
        pump(&runtime, cx);
        let resumed = watches(&mut computer);
        assert_eq!(resumed.len(), 1);
        computer.rpc.item(resumed[0], frame);
        assert_eq!(notice(cx), None);
    }

    #[gpui::test]
    fn a_reveal_during_a_reload_leaves_the_folder_loadable(cx: &mut TestAppContext) {
        let runtime = runtime();
        let _entered = runtime.enter();
        let (files, cx) = super::super::test_support::setup(cx);
        let (mut computer, engine) = RemoteComputer::new();
        let state = files.read_with(cx, |files, _| files.state().clone());
        state.update(cx, |state, cx| state.attach_engine(engine, cx));
        pump(&runtime, cx);
        let listings = |computer: &mut RemoteComputer, cx: &mut gpui::VisualTestContext| {
            pump(&runtime, cx);
            computer.requests(zuse_rpc::methods::LIST_WORKSPACE_DIRECTORY)
        };
        let answer = |computer: &RemoteComputer, id: u64, names: &[&str]| {
            let entries = names
                .iter()
                .map(|name| entry(name, zuse_protocol::WorkspaceEntryKind::File))
                .collect::<Vec<_>>();
            computer.rpc.reply(zuse_rpc::ServerFrame {
                id,
                ok: Some(json!({
                    "directory": "", "entries": entries, "nextCursor": null,
                    "truncated": false, "checkoutId": "checkout",
                })),
                ..Default::default()
            });
        };
        let rows = |cx: &mut gpui::VisualTestContext| {
            pump(&runtime, cx);
            files.read_with(cx, |files, _| files.tree.node("").unwrap().children.clone())
        };
        let changed = |cx: &mut gpui::VisualTestContext, sequence: u64| {
            files.update(cx, |files, cx| {
                files.watch_sequence = Some(sequence - 1);
                files.apply_workspace_changes(
                    serde_json::from_value(json!({
                        "sequence": sequence, "resyncRequired": false,
                        "changes": [{ "kind": "modified", "path": "a.txt" }],
                    }))
                    .unwrap(),
                    cx,
                );
            });
        };
        // Whatever attaching asked for settles first.
        for id in listings(&mut computer, cx) {
            answer(&computer, id, &["a.txt"]);
        }
        assert_eq!(rows(cx), ["a.txt"]);

        changed(cx, 1);
        let reload = listings(&mut computer, cx)[0];
        files.update(cx, |files, cx| files.reveal_file("b.txt".into(), cx));
        let reveal = listings(&mut computer, cx)[0];
        answer(&computer, reveal, &["a.txt", "b.txt"]);
        assert_eq!(rows(cx), ["a.txt", "b.txt"]);
        // The overtaken listing predates the file the reveal shows.
        answer(&computer, reload, &["a.txt"]);
        assert_eq!(rows(cx), ["a.txt", "b.txt"]);

        for (sequence, names) in [(2, ["a.txt", "c.txt"]), (3, ["a.txt", "d.txt"])] {
            changed(cx, sequence);
            let reload = listings(&mut computer, cx);
            assert_eq!(reload.len(), 1);
            answer(&computer, reload[0], &names);
            assert_eq!(rows(cx), names);
        }
    }

    #[gpui::test]
    fn a_deleted_file_keeps_its_row_until_a_listing_confirms(cx: &mut TestAppContext) {
        let (files, cx) = super::super::test_support::setup(cx);
        files.update(cx, |files, cx| {
            files.tree.select("a.txt");
            files.apply_workspace_changes(
                serde_json::from_value(json!({
                    "sequence": 1, "resyncRequired": false,
                    "changes": [{ "kind": "removed", "path": "a.txt" }],
                }))
                .unwrap(),
                cx,
            );
            assert_eq!(files.tree.selected(), Some("a.txt"));
            assert!(
                files
                    .tree
                    .node("")
                    .unwrap()
                    .children
                    .contains(&"a.txt".into())
            );
        });
    }
}
