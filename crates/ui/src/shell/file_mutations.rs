//! Coordinate structural changes across every editor of the affected workspace.
use super::*;
use crate::files::{client::WorkspaceFilesClient, mutations::MutationIntent};
use zuse_protocol::{
    DeleteWorkspaceEntryRequest, MoveWorkspaceEntryRequest, WorkspaceMutationOutcome,
};

impl ChatSurface {
    pub(super) fn start_file_mutation(
        &mut self,
        source: Entity<FilesSurface>,
        intent: MutationIntent,
        cx: &mut Context<Self>,
    ) {
        self.start_file_mutations(source, vec![intent], cx);
    }

    /// Run a multi-entry move or delete one entry at a time through the same
    /// guarded path as a single operation. The filesystem has no transaction,
    /// so the first failure stops the queue and completed entries stay applied.
    pub(super) fn start_file_mutations(
        &mut self,
        source: Entity<FilesSurface>,
        intents: Vec<MutationIntent>,
        cx: &mut Context<Self>,
    ) {
        let total = intents.len();
        self.run_file_mutation_queue(source, intents.into(), total, cx);
    }

    fn run_file_mutation_queue(
        &mut self,
        source: Entity<FilesSurface>,
        mut queue: std::collections::VecDeque<MutationIntent>,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(mut intent) = queue.pop_front() else {
            return;
        };
        if !source.read(cx).accepts_origin(&intent.origin, cx) {
            return;
        }
        let Some(engine) = self.source().read(cx).engine().cloned() else {
            source.update(cx, |files, cx| {
                files.report_mutation_error("Workspace service is unavailable".into(), cx)
            });
            return;
        };
        let surfaces = self
            .chat
            .files
            .values()
            .chain(self.chat.file_surfaces.values())
            .filter(|surface| surface.read(cx).shares_workspace(&intent.origin))
            .cloned()
            .collect::<Vec<_>>();
        if surfaces
            .iter()
            .any(|surface| surface.read(cx).mutation_busy())
        {
            source.update(cx, |files, cx| {
                files.report_mutation_error("Another file operation is still running".into(), cx)
            });
            return;
        }
        for surface in &surfaces {
            surface.update(cx, |files, cx| files.prepare_mutation(intent.clone(), cx));
        }
        let waited_for_save = surfaces
            .iter()
            .any(|surface| surface.read(cx).mutation_has_save());
        let client = WorkspaceFilesClient::new(engine, intent.origin.context.clone());
        cx.spawn(async move |shell, cx| {
            let result: Result<WorkspaceMutationOutcome, String> = async {
                let mut ready = false;
                for _ in 0..400 {
                    if !surfaces
                        .iter()
                        .any(|surface| surface.read_with(cx, |files, _| files.mutation_has_save()))
                    {
                        ready = true;
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(25))
                        .await;
                }
                if !ready {
                    return Err("Wait for the pending save to finish and try again".into());
                }
                if !source.read_with(cx, |files, cx| files.accepts_origin(&intent.origin, cx)) {
                    return Err("Workspace changed before the operation started".into());
                }
                // Only refresh the source revision when our own save was awaited.
                // Otherwise an external edit must cause SourceChanged, not consent.
                if waited_for_save {
                    let page = client
                        .list_directory_snapshot(
                            zuse_protocol::ListWorkspaceDirectoryRequest {
                                target: intent.origin.context.target.clone(),
                                directory: crate::files::model::parent_path(&intent.entry.path)
                                    .unwrap_or_default(),
                                include_ignored: true,
                                cursor: None,
                            },
                            0,
                            Some(&intent.entry.path),
                        )
                        .await
                        .map_err(|e| e.to_string())?;
                    if page.checkout_id != intent.origin.checkout_id {
                        return Err("Workspace changed while saving".into());
                    }
                    let entry = page
                        .entries
                        .into_iter()
                        .find(|entry| entry.path == intent.entry.path)
                        .ok_or("Source no longer exists")?;
                    intent.entry.mutation_revision = entry.mutation_revision;
                }
                let owner_active = shell
                    .update(cx, |shell, cx| {
                        matches!(shell.chrome.route, Route::Chat)
                            && intent.origin.context.target.chat_id.as_deref()
                                == Some(shell.panel_key(cx).as_str())
                    })
                    .unwrap_or(false);
                if !owner_active
                    || !source.read_with(cx, |files, cx| files.accepts_origin(&intent.origin, cx))
                {
                    return Err("File operation cancelled after switching sessions".into());
                }
                let checkout = intent
                    .origin
                    .checkout_id
                    .clone()
                    .ok_or("Workspace identity unavailable")?;
                let revision = intent
                    .entry
                    .mutation_revision
                    .clone()
                    .ok_or("Refresh the tree before trying again")?;
                if let Some(destination) = &intent.destination {
                    client
                        .move_entry(MoveWorkspaceEntryRequest {
                            target: intent.origin.context.target.clone(),
                            operation_id: intent.operation_id.clone(),
                            expected_checkout_id: checkout,
                            source_path: intent.entry.path.clone(),
                            destination_path: destination.clone(),
                            expected_source_revision: revision,
                            expected_kind: intent.entry.kind,
                        })
                        .await
                        .map_err(|e| e.to_string())
                } else {
                    client
                        .delete_entry(DeleteWorkspaceEntryRequest {
                            target: intent.origin.context.target.clone(),
                            operation_id: intent.operation_id.clone(),
                            expected_checkout_id: checkout,
                            path: intent.entry.path.clone(),
                            expected_source_revision: revision,
                            expected_kind: intent.entry.kind,
                            recursive: intent.entry.kind
                                == zuse_protocol::WorkspaceEntryKind::Directory,
                        })
                        .await
                        .map_err(|e| e.to_string())
                }
            }
            .await;
            let mut applied = false;
            for surface in &surfaces {
                applied |=
                    surface.update(cx, |files, cx| files.finish_mutation(&intent, &result, cx));
            }
            if applied {
                let _ = shell.update(cx, |shell, cx| {
                    shell.run_file_mutation_queue(source, queue, total, cx)
                });
            } else if total > 1 {
                let completed = total - queue.len() - 1;
                source.update(cx, |files, cx| {
                    if let Some(message) = files.mutation_error() {
                        let message = batch_failure_message(&intent, completed, total, &message);
                        files.report_mutation_error(message, cx);
                    }
                });
            }
        })
        .detach();
    }
}

/// Name what already happened: completed entries are not rolled back.
fn batch_failure_message(
    intent: &MutationIntent,
    completed: usize,
    total: usize,
    message: &str,
) -> String {
    let verb = if intent.destination.is_some() {
        "Moved"
    } else {
        "Deleted"
    };
    let path = &intent.entry.path;
    let name = path.rsplit('/').next().unwrap_or(path);
    format!("{verb} {completed} of {total} — {name}: {message}")
}
