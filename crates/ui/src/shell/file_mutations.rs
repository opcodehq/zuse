//! Coordinate structural changes across every editor of the affected workspace.
use super::*;
use crate::files::{client::WorkspaceFilesClient, mutations::MutationIntent};
use zuse_protocol::{
    DeleteWorkspaceEntryRequest, MoveWorkspaceEntryRequest, WorkspaceMutationOutcome,
};

const WORKSPACE_CHANGED: &str = "Workspace changed before the operation started";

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
    /// So does leaving the chat it was started from.
    pub(super) fn start_file_mutations(
        &mut self,
        source: Entity<FilesSurface>,
        intents: Vec<MutationIntent>,
        cx: &mut Context<Self>,
    ) {
        let visit = self.sync_panel_key(cx);
        let total = intents.len();
        self.run_file_mutation_queue(visit, source, intents.into(), total, cx);
    }

    fn run_file_mutation_queue(
        &mut self,
        visit: u64,
        source: Entity<FilesSurface>,
        mut queue: std::collections::VecDeque<MutationIntent>,
        total: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(mut intent) = queue.pop_front() else {
            return;
        };
        if !source.read(cx).accepts_origin(&intent.origin, cx) {
            let completed = total - queue.len() - 1;
            if completed > 0 {
                let message = batch_failure_message(&intent, completed, total, WORKSPACE_CHANGED);
                source.update(cx, |files, cx| files.report_mutation_error(message, cx));
            }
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
                    return Err(WORKSPACE_CHANGED.into());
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
                            &[intent.entry.path.clone()],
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
                let still_in_front = shell
                    .update(cx, |shell, cx| {
                        matches!(shell.chrome.route, Route::Chat)
                            && shell.sync_panel_key(cx) == visit
                    })
                    .unwrap_or(false);
                if !still_in_front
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
            // Applied even if every panel moved on to another workspace meanwhile.
            let mut applied = matches!(&result, Ok(WorkspaceMutationOutcome::Applied { .. }));
            for surface in &surfaces {
                applied |=
                    surface.update(cx, |files, cx| files.finish_mutation(&intent, &result, cx));
            }
            if applied {
                let _ = shell.update(cx, |shell, cx| {
                    shell.run_file_mutation_queue(visit, source, queue, total, cx)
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};
    use zuse_rpc::{RpcError, RpcReply, methods};

    /// A workspace holding these entries, all folders.
    struct Host(Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Host {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            let mut folders = self.0.lock().unwrap();
            match method {
                methods::LIST_WORKSPACE_DIRECTORY => Ok(RpcReply::Value(json!({
                    "checkoutId": "checkout", "directory": "", "truncated": false,
                    "mutationCapabilities": {"moveEntry": true, "deleteEntry": true},
                    "entries": folders.iter().map(|path| json!({
                        "path": path, "name": path, "kind": "directory",
                        "ignored": false, "readOnly": true, "mutationRevision": "listed",
                    })).collect::<Vec<_>>(),
                }))),
                methods::DELETE_WORKSPACE_ENTRY => {
                    folders.retain(|path| params["path"] != path.as_str());
                    Ok(RpcReply::Value(json!({
                        "status": "applied", "operationId": params["operationId"],
                        "checkoutId": "checkout",
                        "change": {"operationId": params["operationId"], "kind": "removed",
                            "path": params["path"]},
                    })))
                }
                _ => Ok(RpcReply::Stream(Box::pin(futures::stream::pending()))),
            }
        }
    }

    struct Setup {
        runtime: tokio::runtime::Runtime,
        window: gpui::WindowHandle<Shell>,
        host: Arc<Host>,
        files: Entity<FilesSurface>,
        _dir: tempfile::TempDir,
    }

    impl Setup {
        /// Chat `a` in front, its Files panel listing `docs`, `src` and `old`.
        fn new(cx: &mut TestAppContext) -> Self {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let dir = tempfile::tempdir().unwrap();
            cx.update(|cx| {
                gpui_base::init(cx);
                cx.set_global(Theme::default());
                crate::app_menus::init(cx);
                crate::history::init(
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    Default::default(),
                    cx,
                );
                settings::init(Default::default(), dir.path(), cx);
                gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            });
            let host = Arc::new(Host(Mutex::new(
                ["docs", "src", "old"].map(String::from).to_vec(),
            )));
            let entered = runtime.enter();
            let engine =
                crate::state::EngineHandle::from_test_client(zuse_rpc::memory_client(host.clone()));
            let data_dir = dir.path().to_path_buf();
            let window = cx.add_window(move |_, cx| {
                let state = cx.new(|_| {
                    let mut state = AppState::new();
                    state.set_test_engine(engine);
                    state.local_device_id = Some("device".into());
                    state.chats = ["a", "b"]
                        .map(|id| {
                            serde_json::from_value::<zuse_protocol::Chat>(json!({
                                "id": id, "deviceId": "device", "archived": false,
                                "spaceId": "space", "cwd": "/workspace",
                                "checkoutId": "checkout", "createdAt": "2026-01-01T00:00:00Z",
                            }))
                            .unwrap()
                        })
                        .to_vec();
                    state
                });
                let boot = EngineBootConfig {
                    target: None,
                    data_dir,
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                };
                Shell::new(state, boot, cx)
            });
            // The chat in front follows the selection once this update ends.
            window
                .update(cx, |shell, _, cx| shell.open_chat("a".into(), cx))
                .unwrap();
            let files = window
                .update(cx, |shell, window, cx| {
                    shell.with_chat(cx, |chat, cx| {
                        let files = chat.files_explorer(window, cx).unwrap();
                        files.update(cx, |files, cx| files.ensure_loaded(cx));
                        files
                    })
                })
                .unwrap();
            drop(entered);
            let setup = Self {
                runtime,
                window,
                host,
                files,
                _dir: dir,
            };
            setup.settle(cx);
            setup
        }

        /// Let requests and their replies through, all on this thread.
        fn settle(&self, cx: &mut TestAppContext) {
            for _ in 0..20 {
                self.runtime.block_on(async {
                    for _ in 0..50 {
                        tokio::task::yield_now().await;
                    }
                });
                self.park(cx);
            }
        }

        /// What confirming Delete for `paths` in the panel sends.
        fn delete(&self, paths: &[&str], cx: &mut TestAppContext) {
            let _entered = self.runtime.enter();
            self.files.update(cx, |files, cx| {
                let origin = files.interaction_origin(cx).unwrap();
                let intents = paths
                    .iter()
                    .map(|path| MutationIntent {
                        operation_id: format!("delete-{path}"),
                        origin: origin.clone(),
                        entry: files.tree().node(path).unwrap().entry.clone(),
                        destination: None,
                    })
                    .collect();
                cx.emit(FilesEvent::MutateMany(intents));
            });
        }

        fn open(&self, chat: &str, cx: &mut TestAppContext) {
            let _entered = self.runtime.enter();
            self.window
                .update(cx, |shell, _, cx| shell.open_chat(chat.into(), cx))
                .unwrap();
        }

        /// Run the window's side only: requests go out, no reply comes back.
        fn park(&self, cx: &mut TestAppContext) {
            let _entered = self.runtime.enter();
            cx.run_until_parked();
        }

        fn error(&self, cx: &mut TestAppContext) -> String {
            self.files
                .read_with(cx, |files, _| files.mutation_error())
                .unwrap_or_default()
                .to_string()
        }

        fn on_disk(&self) -> Vec<String> {
            self.host.0.lock().unwrap().clone()
        }
    }

    #[gpui::test]
    fn deleting_folders_in_the_files_panel_removes_them(cx: &mut TestAppContext) {
        let setup = Setup::new(cx);
        setup.delete(&["src", "old"], cx);
        setup.settle(cx);
        assert_eq!(
            setup.files.read_with(cx, |files, _| files.mutation_error()),
            None
        );
        assert_eq!(setup.on_disk(), ["docs"]);
        setup.files.read_with(cx, |files, _| {
            assert!(files.tree().node("docs").is_some());
            assert!(files.tree().node("src").is_none());
            assert!(files.tree().node("old").is_none());
        });
    }

    /// Confirm a delete, open `visits` in turn, and only then let it run.
    fn delete_then_visit(visits: &[&str], cx: &mut TestAppContext) {
        let setup = Setup::new(cx);
        setup.delete(&["src"], cx);
        for chat in visits {
            setup.open(chat, cx);
        }
        setup.settle(cx);
        assert_eq!(setup.on_disk(), ["docs", "src", "old"]);
        assert_eq!(
            setup.error(cx),
            "File operation cancelled after switching sessions"
        );
    }

    #[gpui::test]
    fn a_delete_stops_when_its_chat_is_no_longer_in_front(cx: &mut TestAppContext) {
        delete_then_visit(&["b"], cx);
    }

    #[gpui::test]
    fn a_delete_stops_when_its_chat_left_the_front_and_came_back(cx: &mut TestAppContext) {
        delete_then_visit(&["b", "a"], cx);
    }

    #[gpui::test]
    fn switching_chats_during_a_batch_says_how_much_was_done(cx: &mut TestAppContext) {
        let setup = Setup::new(cx);
        setup.delete(&["src", "old"], cx);
        // The first request is sent; its reply waits for the runtime.
        setup.park(cx);
        setup.open("b", cx);
        setup.settle(cx);
        assert_eq!(setup.on_disk(), ["docs", "old"]);
        assert_eq!(
            setup.error(cx),
            "Deleted 1 of 2 — old: File operation cancelled after switching sessions"
        );
        setup.files.read_with(cx, |files, _| {
            assert!(files.tree().node("old").is_some());
        });
    }

    #[gpui::test]
    fn a_batch_whose_workspace_changes_says_how_much_was_done(cx: &mut TestAppContext) {
        let setup = Setup::new(cx);
        setup.delete(&["src", "old"], cx);
        setup.park(cx);
        {
            let _entered = setup.runtime.enter();
            setup
                .window
                .update(cx, |shell, _, cx| {
                    shell.state.update(cx, |state, cx| {
                        state.chats[0].cwd = Some("/elsewhere".into());
                        cx.notify();
                    })
                })
                .unwrap();
        }
        setup.settle(cx);
        assert_eq!(setup.on_disk(), ["docs", "old"]);
        assert_eq!(
            setup.error(cx),
            format!("Deleted 1 of 2 — old: {WORKSPACE_CHANGED}")
        );
    }
}
