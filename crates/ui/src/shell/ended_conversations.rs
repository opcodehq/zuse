//! Conversations whose owner is gone leave the window at once. A deleted
//! Intern, a deleted cloud computer or an archived cloud chat
//! ([`AppState::conversation_gone`]) closes every tab of it: the
//! conversation in front, the cloud tabs kept behind it, its sidebar thread
//! tabs and its Intern's panel. The user lands where closing the last tab
//! lands: the next sidebar tab, else the new-chat canvas. On another page
//! (New Intern, Settings) nothing moves: the tabs close on the way back.
use super::*;
use crate::state::{Conversation, Ended};

impl Shell {
    /// Close whatever shows a conversation that ended. Runs on every state
    /// change; it acts only when something new ended (or the conversation
    /// in front changed under a deleted Intern).
    pub(super) fn close_ended_conversations(&mut self, cx: &mut Context<Self>) {
        let revision = self.state.read(cx).ended_revision();
        let front_gone = self.front_conversation_gone(cx);
        if revision == self.ended_seen && front_gone.is_none() {
            return;
        }
        // Closing it here would take the page on screen away, with what was
        // typed there. [`Shell::set_route`] asks again back on the chat.
        if front_gone.is_some() && !matches!(self.route, Route::Chat) {
            return;
        }
        self.ended_seen = revision;
        if let Some((sidebar, ended)) = front_gone {
            tracing::info!(conversation = %sidebar, ?ended, "closing a conversation that ended");
            // Lands as closing its last tab does: the next sidebar tab,
            // else the new-chat canvas.
            if !self.close_sidebar_thread_tab(&sidebar, cx) {
                self.open_new_session(None, cx);
            }
            if self.front_conversation_gone(cx).is_some() {
                self.with_chat(cx, |chat, _| chat.drop_cloud_front());
            }
        }
        let state = self.state.clone();
        self.with_chat(cx, |chat, cx| chat.forget_ended_cloud_tabs(&state, cx));
        let gone = |id: &str, state: &AppState| match RowId::parse(id).workspace() {
            Some(workspace) => state
                .conversation_gone(Conversation::Cloud(workspace))
                .is_some(),
            None => state.conversation_gone(Conversation::Chat(id)).is_some(),
        };
        let state = self.state.read(cx);
        self.sidebar_thread_tabs.retain(|id| !gone(id, state));
        self.release_deleted_intern_panel(cx);
        cx.notify();
    }

    /// The conversation in front, by its sidebar id, when its owner is
    /// gone: a cloud conversation whose computer ended, or a chat on this
    /// computer that belonged to a deleted Intern.
    fn front_conversation_gone(&self, cx: &App) -> Option<(String, Ended)> {
        let state = self.state.read(cx);
        if let Some(view) = self.chat(cx).front.cloud() {
            let workspace = &view.read(cx).target.workspace;
            return state
                .conversation_gone(Conversation::Cloud(workspace))
                .map(|ended| (RowId::cloud_key(workspace), ended));
        }
        // Only this computer's own chats: another computer's Interns are
        // its own to list.
        let front = self.front_chat(cx)?;
        if !matches!(
            self.front_source(cx),
            crate::computers::ChatSource::Local(_)
        ) {
            return None;
        }
        let ended = state.conversation_gone(Conversation::Chat(&front.chat))?;
        let sidebar = state
            .chats
            .iter()
            .find(|chat| chat.id == front.chat)
            .map(|chat| chat.thread_id().to_owned())
            .unwrap_or(front.chat);
        Some((sidebar, ended))
    }
}

impl ChatSurface {
    /// Cloud tabs kept behind the one in front whose computer ended go,
    /// with the tab each one last had in front.
    pub(super) fn forget_ended_cloud_tabs(
        &mut self,
        state: &Entity<AppState>,
        cx: &mut Context<Self>,
    ) {
        let gone = |workspace: &str, cx: &App| {
            state
                .read(cx)
                .conversation_gone(Conversation::Cloud(workspace))
                .is_some()
        };
        let before = self.chat.cloud_tabs.conversations().len();
        self.chat
            .cloud_tabs
            .forget_where(|workspace, cx| gone(workspace, cx), cx);
        if self.chat.cloud_tabs.conversations().len() != before {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use serde_json::{Value, json};

    /// A controller that never answers: the views only need to exist.
    struct Pending;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Pending {
        async fn handle(
            &self,
            _: &str,
            _: Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            futures::future::pending::<()>().await;
            unreachable!()
        }
    }
    fn shell(cx: &mut TestAppContext, dir: &std::path::Path) -> gpui::WindowHandle<Shell> {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
        });
        cx.add_window(|_, cx| {
            let state = cx.new(|cx| {
                let mut state = AppState::new();
                state.apply_cloud_account(json!({"user":{"id":"owner"},"orgId":null}));
                state.apply_cloud_sidebar_catalog(
                    &json!({"accountId":"owner","organizationId":null,"ownerId":"owner","projects":[]}),
                    &json!({"accountId":"owner","organizationId":null,"workspaces":[]}),
                    cx,
                );
                state
            });
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: dir.into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        })
    }
    fn target(workspace: &str, session: &str) -> crate::state::CloudTarget {
        crate::state::CloudTarget {
            controller: crate::state::Controller::from_test_client(zuse_rpc::memory_client(
                std::sync::Arc::new(Pending),
            )),
            subject: "owner".into(),
            organization: None,
            workspace: workspace.into(),
            initial_session: session.into(),
        }
    }
    fn open(shell: &mut Shell, workspace: &str, session: &str, cx: &mut Context<Shell>) {
        shell.open_cloud_conversation(
            target(workspace, session),
            json!({"workspaceId":workspace,"title":"seo agent"}),
            json!({}),
            cx,
        );
    }
    fn open_workspaces(shell: &Shell, cx: &App) -> Vec<String> {
        let chat = shell.chat(cx);
        chat.front
            .cloud()
            .into_iter()
            .chain(chat.cloud_tabs.conversations())
            .map(|view| view.read(cx).target.workspace.clone())
            .collect()
    }

    /// REGRESSION GUARD (2026-12-17, prod): the owner deleted the cloud
    /// Intern "seo agent" and its chat stayed open in its tab, still
    /// showing its question card and "Unarchive this thread before
    /// connecting." with Reconnect. Deleting an Intern now closes every tab
    /// of its conversations at once (its own computer's and its threads'),
    /// lands on the new-chat canvas, and its conversation never opens again.
    #[gpui::test]
    fn deleting_a_intern_closes_its_tabs(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, _| {
                    state
                        .cloud_intern_workspaces
                        .insert("seo".into(), "intern-computer".into());
                    let snapshot: zuse_protocol::interns::InternSnapshot =
                        serde_json::from_value(json!({
                            "intern": serde_json::to_value(
                                zuse_protocol::interns::launch_placeholder(&json!({
                                    "internId": "seo", "commandId": "intern-launch-seo",
                                    "action": {"type": "create", "config": {"name": "seo agent",
                                        "purpose": "", "homeDeviceId": "", "workerDeviceId": "",
                                        "repositories": [],
                                        "coordinatorModel": {"harness": "claude-code", "model": "claude-sonnet-5"},
                                        "maxConcurrentWorkers": 4, "maxFollowups": 3}}
                                })).unwrap()
                            ).unwrap(),
                            "files": [], "events": [],
                            "threads": {"intern-worker-1": {"workspaceId": "thread-computer", "sessionId": "t"}}
                        }))
                        .unwrap();
                    state.cloud_intern_snapshots.insert("seo".into(), snapshot);
                });
                // A thread's conversation, then the Intern's own in front.
                open(shell, "thread-computer", "t", cx);
                open(shell, "intern-computer", "intern-seo-0", cx);
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                assert!(
                    open_workspaces(shell, cx).contains(&"intern-computer".to_owned()),
                    "the Intern's conversation is open in front"
                );
                // Deleted from this app (or seen gone from the list).
                shell.state.update(cx, |state, cx| {
                    state.forget_cloud_intern("seo");
                    cx.notify();
                });
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                let left = open_workspaces(shell, cx);
                assert!(
                    !left
                        .iter()
                        .any(|w| w == "intern-computer" || w == "thread-computer"),
                    "every tab of the deleted Intern closed: {left:?}"
                );
                assert!(
                    shell.chat(cx).front.cloud().is_none(),
                    "nothing of it in front"
                );
                assert!(shell.state.read(cx).intern_deleted("seo"));
                // Its conversation never opens again (a stale link or row).
                open(shell, "intern-computer", "intern-seo-0", cx);
                assert!(shell.chat(cx).front.cloud().is_none());
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }

    /// A cloud chat whose computer its own connection reads as deleted (from
    /// another app, or its Computer menu) closes the same way.
    #[gpui::test]
    fn a_conversation_whose_computer_was_deleted_closes(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        let window = shell(cx, dir.path());
        window
            .update(cx, |shell, _, cx| open(shell, "task", "session", cx))
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                // In front, and as its own chat's tab.
                assert!(open_workspaces(shell, cx).iter().all(|w| w == "task"));
                assert!(shell.chat(cx).front.cloud().is_some());
                shell.state.update(cx, |state, cx| {
                    assert!(state.end_cloud_conversation("task", Ended::Deleted, cx));
                    cx.notify();
                });
            })
            .unwrap();
        window
            .update(cx, |shell, _, cx| {
                assert!(open_workspaces(shell, cx).is_empty());
            })
            .unwrap();
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }

    /// REGRESSION GUARD (2026-12-25): the chat behind New Intern was deleted
    /// and closing it took the page away: the form was gone, and an Intern
    /// created just then was never opened. The page stays, and the chat is
    /// closed on the way back, whether that is Cancel or the next chat.
    #[gpui::test]
    fn a_page_on_screen_outlives_the_chat_behind_it(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            let mut settings = crate::settings::UiSettings::default();
            settings.experimental_interns.insert("user:owner".into());
            crate::settings::init(settings, dir.path(), cx);
        });
        let window = shell(cx, dir.path());
        for (chat, next) in [("task", None), ("task-2", Some("created"))] {
            window
                .update(cx, |shell, _, cx| open(shell, chat, "session", cx))
                .unwrap();
            window
                .update(cx, |shell, _, cx| {
                    shell.open_new_intern(cx);
                    assert!(matches!(shell.route, Route::Intern));
                    shell.state.update(cx, |state, cx| {
                        assert!(state.end_cloud_conversation(chat, Ended::Deleted, cx));
                        cx.notify();
                    });
                })
                .unwrap();
            window
                .update(cx, |shell, _, cx| {
                    assert!(matches!(shell.route, Route::Intern), "the page stays");
                    assert!(shell.intern_ui.page.is_some());
                    match next {
                        Some(next) => open(shell, next, "session", cx),
                        None => shell.leave_intern_page(cx),
                    }
                })
                .unwrap();
            window
                .update(cx, |shell, _, cx| {
                    assert!(matches!(shell.route, Route::Chat));
                    let left = open_workspaces(shell, cx);
                    assert!(left.iter().all(|w| Some(w.as_str()) == next), "{left:?}");
                    let front = shell.chat(cx).front.cloud().cloned();
                    let front = front.map(|view| view.read(cx).target.workspace.clone());
                    assert_eq!(front.as_deref(), next);
                })
                .unwrap();
        }
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
}
