use std::{collections::HashSet, time::Duration};

use gpui::Context;
use zuse_protocol::{WorkspaceFileChangeKind, WorkspaceFileChanges};

use super::{
    FilesEvent, FilesSurface,
    client::{FilesClientError, WorkspaceFilesClient},
    model::parent_path,
};

impl FilesSurface {
    pub(super) fn should_watch(&self, cx: &gpui::App) -> bool {
        // A projectless explorer may not have a resolvable home on its host.
        // Start its watcher only after the root listing succeeds.
        let projectless_explorer = !self.presentation.is_editor()
            && self
                .state
                .read(cx)
                .chats
                .iter()
                .any(|chat| chat.id == self.chat_id && chat.space_id.is_none());
        // An editor opened by absolute path beyond the workspace has nothing
        // the workspace watcher can report; outside files never register one.
        let outside_editor = self.presentation.is_editor()
            && self
                .editor_path
                .as_deref()
                .is_some_and(super::path_is_outside);
        !outside_editor && (!projectless_explorer || self.tree_has_content())
    }

    pub(super) fn watch_connection_changed(&self, cx: &gpui::App) -> bool {
        let current = self.state.read(cx).engine();
        match (&self.watch_engine, current) {
            (Some(previous), Some(current)) => !previous.same_connection(current),
            (None, Some(_)) => self.request_context.is_some() && self.should_watch(cx),
            (Some(_), None) => true,
            (None, None) => false,
        }
    }

    pub(super) fn stop_watch(&mut self) {
        self.watch_task = None;
        self.watch_engine = None;
        self.watch_sequence = None;
    }

    pub(super) fn restart_watch(&mut self, cx: &mut Context<Self>) {
        self.stop_watch();
        self.ensure_watch(cx);
    }

    pub(super) fn ensure_watch(&mut self, cx: &mut Context<Self>) {
        if !self.active || !self.should_watch(cx) {
            return;
        }
        if self.request_context.is_none() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            self.stop_watch();
            return;
        };
        if self.watch_task.is_some()
            && self
                .watch_engine
                .as_ref()
                .is_some_and(|current| current.same_connection(&engine))
        {
            return;
        }
        self.watch_sequence = None;
        self.watch_engine = Some(engine);
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let client = this
                    .read_with(cx, |surface, cx| {
                        let context = surface.request_context.clone()?;
                        let engine = surface.state.read(cx).engine().cloned()?;
                        Some(WorkspaceFilesClient::new(engine, context))
                    })
                    .ok()
                    .flatten();
                let Some(client) = client else {
                    return;
                };
                match client.watch().await {
                    Ok(mut receiver) => {
                        let _ = this.update(cx, |surface, cx| {
                            if surface.watch_error.take().is_some() {
                                cx.notify();
                            }
                        });
                        while let Some(value) = receiver.recv().await {
                            let frame = serde_json::from_value::<WorkspaceFileChanges>(value);
                            if this
                                .update(cx, |surface, cx| match frame {
                                    Ok(frame) => surface.apply_workspace_changes(frame, cx),
                                    Err(error) => {
                                        surface.watch_error = Some(
                                            format!("File updates could not be decoded: {error}")
                                                .into(),
                                        );
                                        cx.notify();
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        if this
                            .update(cx, |surface, cx| {
                                surface.watch_error =
                                    Some("File updates interrupted — retrying".into());
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(error) => {
                        let unsupported = matches!(error, FilesClientError::Unsupported(_));
                        if this
                            .update(cx, |surface, cx| {
                                surface.watch_error = Some(error.to_string().into());
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        if unsupported {
                            return;
                        }
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        }));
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
                    self.tree.remove(&change.path);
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
