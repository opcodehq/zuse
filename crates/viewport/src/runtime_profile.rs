//! Native host profile changes retire presentation state, never execution graphs.
use super::*;

impl WorkspaceView {
    pub(super) fn receive_workspace_content_access(
        &mut self,
        frame: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(id) = frame["id"].as_u64().filter(|id| {
            self.pending
                .get(id)
                .is_some_and(|method| method == methods::WATCH_WORKSPACE_CONTENT_ACCESS)
        }) else {
            return false;
        };
        let value = frame.get("item").or_else(|| frame.get("ok"));
        match value.and_then(|value| value["state"].as_str()) {
            Some("revoked") if !self.workspace_content_revoked => {
                let profile = self.runtime_profile_id.clone();
                let binding = self.runtime_profile_binding.clone();
                // Retire old readers on this still-live transport, retaining
                // the authority stream and already admitted mutations.
                let readers = self
                    .pending
                    .iter()
                    .filter(|(other, method)| {
                        **other != id && methods::request(method, &Value::Null).retryable_read()
                    })
                    .map(|(id, _)| *id)
                    .collect::<Vec<_>>();
                for reader in readers {
                    self.cancel(reader);
                }
                self.retire_runtime_profile(cx);
                self.runtime_profile_id = profile;
                self.runtime_profile_binding = binding;
                self.workspace_content_revoked = true;
                self.pending
                    .insert(id, methods::WATCH_WORKSPACE_CONTENT_ACCESS.into());
                self.error = Some(
                    "Chat access was revoked. Open workspace settings to review your access."
                        .into(),
                );
                self.status = "Workspace content access revoked".into();
                // Refetch permitted administration/billing. No old cost or
                // membership payload is retained after a confirmed denial.
                self.call(methods::CLOUD_ACCOUNT_STATUS, json!({}));
            }
            Some("available") if self.workspace_content_revoked => {
                self.workspace_content_revoked = false;
                self.error = None;
                self.cancel(id);
                self.call(methods::LOCAL_DEVICE, json!({}));
            }
            _ => {}
        }
        cx.notify();
        true
    }
    pub(super) fn retire_runtime_profile(&mut self, cx: &mut Context<Self>) {
        self.workspace_content_revoked = false;
        self.stash_draft(cx);
        self.persist_drafts(cx);
        if let Some(previous) = &self.runtime_profile_id {
            self.runtime_profile_projects
                .insert(previous.clone(), self.project.clone());
            self.runtime_profile_navigation.insert(
                previous.clone(),
                self.selected
                    .as_ref()
                    .and_then(|chat| chat["id"].as_str())
                    .map(str::to_owned),
            );
        }
        // The old journal above includes the displaced draft and edit copy.
        // Drop its timer/lease without restoring private text into the next scope.
        self.queue_edit = None;
        self.interrupt_connection_requests(&Value::Null, cx);
        self.clear_workspace(cx);
        self.stop_transcript();
        self.selected = None;
        self.project = None;
        self.chats.clear();
        self.chat_rows.clear();
        self.spaces.clear();
        self.sessions.clear();
        self.repos.clear();
        self.messages.clear();
        self.transcript_state = Default::default();
        self.context_usage = None;
        self.history_growth = None;
        self.history_auto_from = None;
        self.import_requests.clear();
        self.creation_source_requests.clear();
        self.sidebar_control_requests.clear();
        self.creation_source_checkout = None;
        self.creation_checkout = Default::default();
        self.creation_source_picker
            .update(cx, |picker, cx| picker.clear_selection(cx));
        self.drafts.clear();
        self.send_draft.clear();
        self.uncertain_drafts.clear();
        self.attachments.clear();
        self.queue_unconfirmed.clear();
        self.queue_paused = false;
        self.uncertain_save = None;
        self.file_reconcile = None;
        self.file_reconnect_needed = false;
        self.access_unconfirmed = None;
        self.model_unconfirmed.clear();
        self.input_answers.clear();
        self.input_editing = None;
        self.expanded_parts.clear();
        self.expanded_alert = None;
        self.dismissed_alerts.clear();
        self.tool_results.clear();
        self.tool_result_requests.clear();
        self.previews.clear();
        self.preview_pending.clear();
        self.preview_open = None;
        self.terminal_tabs.clear();
        self.terminal_host = None;
        self.error = None;
        self.connection_notice = None;
        self.draft_journal_error = None;
        self.archive_query.clear();
        self.archive_error = None;
        self.archive_page = 0;
        self.show_archive = false;
        self.project_archive = Default::default();
        self.cloud_archive = Default::default();
        self.usage_dashboard = None;
        self.usage_open = false;
        self.usage_pending = false;
        self.usage_project = None;
        self.usage_requests.clear();
        self.zappers = Default::default();
        self.plugin_state = Default::default();
        self.plugin_request = None;
        self.plugin_setup = None;
        self.plugin_setup_events = None;
        self.plugin_detail = None;
        self.plugin_detail_menu = Default::default();
        self.plugins_add_menu = false;
        self.billing = Default::default();
        self.cloud = Default::default();
        self.cloud.mode = self.cloud_controller;
        self.cloud_models = Default::default();
        self.model_host = Default::default();
        self.picker_catalog = Default::default();
        self.picker_scope = None;
        self.picker_active = None;
        self.model_save = None;
        self.model_options.clear();
        self.model_dirty = false;
        self.model_confirmed = false;
        self.providers.clear();
        self.provider_account_rows.clear();
        self.provider_account_events.clear();
        self.provider_account_requests.clear();
        self.accounts = Value::Null;
        self.repository_panel
            .update(cx, |panel, cx| panel.bind_owner(None, cx));
        for input in [
            &self.file_editor,
            &self.input_text,
            &self.secret_text,
            &self.billing_cap,
            &self.billing_limit_inputs[0],
            &self.billing_limit_inputs[1],
            &self.session_search,
            &self.archive_search,
            &self.project_input,
            &self.plugin_search,
            &self.plugin_installed_search,
            &self.cloud_branch,
            &self.cloud_sync_path,
        ] {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        self.composer_generation = self.composer_generation.wrapping_add(1);
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), cx));
        self.draft_journal_ready = false;
        self.draft_journal_last = None;
        self.team_requests.clear();
        self.repository_requests.clear();
        self.team_card
            .update(cx, |card, cx| card.set_owner(None, cx));
        self.runtime_profile_id = None;
        self.runtime_profile_binding = None;
        cx.notify();
    }
    pub(super) fn observe_runtime_profile(
        &mut self,
        value: &Value,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(profile) = value["profileId"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 128)
        else {
            return false;
        };
        let binding = value["profileBinding"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                value["capabilities"]
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .find_map(|cap| {
                        cap.strip_prefix("workspace-runtime-binding:")
                            .map(str::to_owned)
                    })
            });
        let Some(binding) = binding else {
            return false;
        };
        if self.runtime_profile_id.as_deref() == Some(profile)
            && self.runtime_profile_binding.as_deref() == Some(binding.as_str())
        {
            return false;
        }
        let changed = self.runtime_profile_id.is_some();
        if changed {
            self.retire_runtime_profile(cx);
        }
        self.project = self
            .runtime_profile_projects
            .get(profile)
            .cloned()
            .flatten();
        self.runtime_profile_id = Some(profile.to_owned());
        self.runtime_profile_binding = Some(binding);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[gpui::test]
    fn same_membership_content_revocation_preserves_transport_but_retires_private_cache(
        cx: &mut TestAppContext,
    ) {
        cx.update(initialize);
        let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
        let (_events, events) = futures::channel::mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            WorkspaceView::new(Transport { requests, events }, window, cx)
        });
        window
            .update(cx, |view, _, cx| {
                view.device_id = Some("00000000-0000-4000-8000-000000000001".into());
                view.observe_runtime_profile(
                    &json!({"profileId":"same-membership","profileBinding":"same-binding"}),
                    cx,
                );
                view.connected = true;
                view.connection_epoch = 17;
                view.cloud_account = json!({"user":{"id":"actor"},"orgId":"org"});
                view.chats = vec![json!({"id":"private","title":"private-title"})];
                view.selected = Some(json!({"id":"private","deviceId":view.device_id}));
                view.input
                    .update(cx, |input, cx| input.set_value("private-draft".into(), cx));
                let access = view.call(methods::WATCH_WORKSPACE_CONTENT_ACCESS, json!({}));
                let private_watch = view.call(methods::WATCH_CHATS, json!({}));
                let mutation = view.call(
                    methods::MUTATE,
                    json!({"op":"renameChat","chatId":"private","title":"changed"}),
                );
                while outgoing.try_recv().is_ok() {}
                view.receive(json!({"id":access,"item":{"state":"unknown"}}), cx);
                assert!(!view.workspace_content_revoked);
                assert_eq!(view.chats.len(), 1);
                view.receive(json!({"id":access,"item":{"state":"revoked"}}), cx);
                assert!(view.workspace_content_revoked);
                assert!(view.chats.is_empty());
                assert!(view.selected.is_none());
                assert!(view.input.read(cx).value(cx).is_empty());
                assert_eq!(view.runtime_profile_id.as_deref(), Some("same-membership"));
                assert_eq!(
                    view.runtime_profile_binding.as_deref(),
                    Some("same-binding")
                );
                assert!(view.connected);
                assert_eq!(view.connection_epoch, 17);
                assert_eq!(
                    view.pending.get(&access).map(String::as_str),
                    Some(methods::WATCH_WORKSPACE_CONTENT_ACCESS)
                );
                let mut account_refresh = false;
                let mut private_cancelled = false;
                while let Ok(frame) = outgoing.try_recv() {
                    assert!(
                        !(frame["cancel"] == true
                            && (frame["id"] == access || frame["id"] == mutation))
                    );
                    private_cancelled |= frame["cancel"] == true && frame["id"] == private_watch;
                    if frame["method"] == methods::CLOUD_ACCOUNT_STATUS {
                        account_refresh = true;
                        assert_eq!(frame["epoch"], 17);
                    }
                }
                assert!(account_refresh);
                assert!(private_cancelled);
                view.receive(json!({"id":access,"item":{"state":"unknown"}}), cx);
                assert!(view.workspace_content_revoked);
                view.receive(json!({"id":access,"item":{"state":"available"}}), cx);
                assert!(!view.workspace_content_revoked);
                assert!(view.chats.is_empty());
                let mut verify = false;
                while let Ok(frame) = outgoing.try_recv() {
                    if frame["method"] == methods::LOCAL_DEVICE {
                        verify = true;
                        assert_eq!(frame["epoch"], 17);
                        // The identity recovery probe is deliberately unbound;
                        // subsequent private calls use its returned binding.
                        assert!(frame["params"]["_zuseProfile"].is_null());
                    }
                }
                assert!(verify);
            })
            .unwrap();
    }

    #[gpui::test]
    fn foreground_profile_fences_calls_drafts_and_late_journal_replies(cx: &mut TestAppContext) {
        cx.update(initialize);
        let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
        let (_events, events) = futures::channel::mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            WorkspaceView::new(Transport { requests, events }, window, cx)
        });
        window.update(cx, |view, _, cx| {
            view.device_id = Some("00000000-0000-4000-8000-000000000001".into());
            let first = json!({"profileId":"membership-a","profileBinding":"generation-a"});
            assert!(!view.observe_runtime_profile(&first, cx));
            view.connected = true;
            view.connection_epoch = 17;
            view.status = "Local engine connected".into();
            view.draft_journal_ready = true;
            view.project = Some(json!({"path":"/first-workspace"}));
            view.input.update(cx, |input, cx| input.set_value("Private first-workspace draft".into(), cx));
            let first_watch = view.call(methods::WATCH_CHATS, json!({}));
            view.receive(json!({"id":first_watch,"item":[{"id":"overlap","title":"First workspace"}]}), cx);
            assert_eq!(view.chats[0]["title"], "First workspace");
            let call = view.call(methods::MUTATE, json!({"op":"createChat","chatId":"overlap"}));
            assert!(view.observe_runtime_profile(&json!({"profileId":"membership-b","profileBinding":"generation-b"}), cx));
            assert!(view.connected);
            assert_eq!(view.status.as_str(), "Local engine connected");
            assert!(!view.pending.contains_key(&call));
            assert!(view.input.read(cx).value(cx).is_empty());
            assert!(view.project.is_none());
            assert!(view.chats.is_empty());
            let second_watch = view.call(methods::WATCH_CHATS, json!({}));
            view.receive(json!({"id":second_watch,"item":[{"id":"overlap","title":"Second workspace"}]}), cx);
            view.receive(json!({"id":first_watch,"item":[{"id":"overlap","title":"Stale first workspace"}]}), cx);
            assert_eq!(view.chats[0]["title"], "Second workspace");
            let stale = json!({"browserDrafts":{"deviceId":view.device_id,"profileScope":"membership-a","journal":{"drafts":[{"key":"new:","text":"MUST NOT RESTORE","notSent":true}]}}});
            assert!(view.receive_draft_journal(&stale, cx));
            assert!(view.input.read(cx).value(cx).is_empty());
            let mut captured = None;
            let mut saved = false;
            while let Ok(frame) = outgoing.try_recv() {
                if frame["id"] == call { captured = Some(frame["params"]["_zuseProfile"].clone()); }
                if frame["ui"] == "saveDrafts" { assert_eq!(frame["profileScope"],"membership-a"); saved = true; }
            }
            assert_eq!(captured, Some(json!("generation-a")));
            assert!(saved);
            view.observe_runtime_profile(&json!({"profileId":"membership-a","profileBinding":"generation-a-return"}), cx);
            assert_eq!(view.project.as_ref().unwrap()["path"],"/first-workspace");
            assert_eq!(view.runtime_profile_binding.as_deref(),Some("generation-a-return"));
            assert!(view.chats.is_empty());
            let return_watch = view.call(methods::WATCH_CHATS, json!({}));
            view.receive(json!({"id":return_watch,"item":[{"id":"overlap","title":"First workspace again"}]}), cx);
            view.receive(json!({"id":second_watch,"item":[{"id":"overlap","title":"Stale second workspace"}]}), cx);
            assert_eq!(view.chats[0]["title"], "First workspace again");
        }).unwrap();
    }
    #[gpui::test]
    fn profile_retirement_clears_queue_lease_catalogs_and_late_billing(cx: &mut TestAppContext) {
        cx.update(initialize);
        let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
        let (_events, events) = futures::channel::mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            WorkspaceView::new(Transport { requests, events }, window, cx)
        });
        window
            .update(cx, |view, _, cx| {
                view.device_id = Some("00000000-0000-4000-8000-000000000001".into());
                view.observe_runtime_profile(
                    &json!({"profileId":"profile-a","profileBinding":"binding-a"}),
                    cx,
                );
                view.connected = true;
                view.workspace_synced = true;
                view.model_confirmed = true;
                view.transcript_state.ready = true;
                view.draft_journal_ready = true;
                view.selected = Some(json!({"id":"overlap","deviceId":view.device_id}));
                view.queue = vec![json!({"id":"queued-a","revision":1})];
                view.input.update(cx, |input, cx| {
                    input.set_value("displaced-a-private".into(), cx)
                });
            })
            .unwrap();
        // TextInput writes are deferred until the window update finishes.
        cx.run_until_parked();
        window.update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "displaced-a-private");
            view.begin_queue_edit(view.queue[0].clone(), cx);
            assert!(view.queue_edit.is_some());
            let lease_call = view.next_id - 1;
            assert!(view.receive_queue_edit(lease_call, &json!({"ok":{"outcome":"acquired","expiresAtMs":1,"leaseId":"lease-a","text":"queued-a-private","attachments":[],"baseTextHash":"hash-a"}}), cx));
        }).unwrap();
        cx.run_until_parked();
        let billing_call = window
            .update(cx, |view, _, cx| {
                assert_eq!(view.input.read(cx).value(cx), "queued-a-private");
                let status = view.call(methods::CLOUD_ACCOUNT_STATUS, json!({}));
                view.receive_billing(
                    &json!({"id":status,"item":{"user":{"id":"actor"},"orgId":"org-a"}}),
                    cx,
                );
                view.refresh_billing(false);
                let billing_call = *view
                    .pending
                    .iter()
                    .find(|(_, method)| method.as_str() == methods::CLOUD_BILLING_SUMMARY)
                    .unwrap()
                    .0;
                view.plugin_state.snapshot =
                    json!({"tenantId":"organization:org-a","connections":[{"id":"private-a"}]});
                view.cloud.account = Some("actor".into());
                view.cloud.projects = vec![json!({"projectId":"private-a"})];
                view.file_editor
                    .update(cx, |input, cx| input.set_value("file-a-private".into(), cx));
                billing_call
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(view.observe_runtime_profile(
                    &json!({"profileId":"profile-b","profileBinding":"binding-b"}),
                    cx
                ));
                assert!(view.queue_edit.is_none());
                assert!(view.plugin_state.tenant().is_none());
                assert!(view.cloud.account.is_none());
                assert!(view.cloud.projects.is_empty());
                assert!(
                    !view
                        .receive_billing(&json!({"id":billing_call,"ok":{"private":"late-a"}}), cx)
                );
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| {
                assert!(view.file_editor.read(cx).value(cx).is_empty());
                view.draft_journal_ready = true;
                view.input
                    .update(cx, |input, cx| input.set_value("draft-b".into(), cx));
            })
            .unwrap();
        cx.run_until_parked();
        window
            .update(cx, |view, _, cx| view.persist_drafts(cx))
            .unwrap();
        let mut saved_a = false;
        let mut saved_b = false;
        while let Ok(frame) = outgoing.try_recv() {
            if frame["ui"] == "saveDrafts" {
                let text = frame["value"].to_string();
                if frame["profileScope"] == "profile-a" {
                    saved_a |=
                        text.contains("displaced-a-private") && text.contains("queued-a-private");
                } else if frame["profileScope"] == "profile-b" {
                    assert!(!text.contains("a-private"));
                    assert!(!text.contains("lease-a"));
                    saved_b |= text.contains("draft-b");
                }
            }
        }
        assert!(saved_a && saved_b);
    }
    #[gpui::test]
    fn account_switch_waits_for_profile_verification_before_loading_team(cx: &mut TestAppContext) {
        cx.update(initialize);
        let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
        let (_events, events) = futures::channel::mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            WorkspaceView::new(Transport { requests, events }, window, cx)
        });
        window.update(cx, |view, _, cx| {
            view.device_id = Some("00000000-0000-4000-8000-000000000001".into());
            view.observe_runtime_profile(&json!({"profileId":"profile-a","profileBinding":"binding-a"}), cx);
            view.connected = true;
            view.connection_epoch = 17;
            view.cloud_account = json!({"user":{"id":"actor"},"orgId":"org-a"});
            let status = view.call(methods::CLOUD_ACCOUNT_STATUS, json!({}));
            while outgoing.try_recv().is_ok() {}
            view.receive(json!({"id":status,"item":{"user":{"id":"actor"},"orgId":"org-b"}}), cx);
            assert!(!view.connected);
            assert_eq!(view.cloud_account["orgId"], "org-b");
            let mut handshake = None;
            while let Ok(frame) = outgoing.try_recv() {
                assert!(!frame["method"].as_str().is_some_and(|method| method.starts_with("CloudWorkspace")));
                if frame["method"] == methods::LOCAL_DEVICE {
                    assert_eq!(frame["epoch"], 17);
                    handshake = Some(frame["id"].as_u64().unwrap());
                }
            }
            view.receive(json!({"id":handshake.unwrap(),"ok":{"deviceId":view.device_id,"profileId":"profile-b","profileBinding":"binding-b","capabilities":[]}}), cx);
            assert!(view.connected);
            let mut next_status = None;
            while let Ok(frame) = outgoing.try_recv() {
                if frame["method"] == methods::CLOUD_ACCOUNT_STATUS { next_status = Some(frame["id"].as_u64().unwrap()); }
            }
            view.receive(json!({"id":next_status.unwrap(),"item":{"user":{"id":"actor"},"orgId":"org-b"}}), cx);
            while let Ok(frame) = outgoing.try_recv() {
                if frame["method"].as_str().is_some_and(|method| method.starts_with("CloudWorkspace")) {
                    assert_eq!(frame["epoch"],17);
                    assert_eq!(frame["params"]["_zuseProfile"],"binding-b");
                }
            }
        }).unwrap();
    }
    #[gpui::test]
    fn stale_uploaded_file_recovers_only_under_its_captured_profile(cx: &mut TestAppContext) {
        cx.update(initialize);
        let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
        let (_events, events) = futures::channel::mpsc::unbounded();
        let window = cx.add_window(|window, cx| {
            WorkspaceView::new(Transport { requests, events }, window, cx)
        });
        window
            .update(cx, |view, _, cx| {
                view.device_id = Some("00000000-0000-4000-8000-000000000001".into());
                view.observe_runtime_profile(
                    &json!({"profileId":"profile-a","profileBinding":"binding-a"}),
                    cx,
                );
                view.input.update(cx, |input, cx| {
                    input.set_value("upload-a-private".into(), cx)
                });
            })
            .unwrap();
        cx.run_until_parked();
        let origin = window
            .update(cx, |view, _, cx| {
                let origin = view.upload_draft_origin(cx);
                assert_eq!(origin["text"], "upload-a-private");
                view.observe_runtime_profile(
                    &json!({"profileId":"profile-b","profileBinding":"binding-b"}),
                    cx,
                );
                view.input
                    .update(cx, |input, cx| input.set_value("keep-b".into(), cx));
                origin
            })
            .unwrap();
        cx.run_until_parked();
        window.update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx),"keep-b");
            let attachment = json!({"path":"/profile-a/uploads/file","name":"file"});
            let frame = json!({"attachment":attachment,"generation":origin["generation"],"epoch":origin["epoch"],"draftOrigin":origin});
            view.receive(frame.clone(), cx);
            let mut cloud_frame = frame;
            cloud_frame["cloudViewport"] = json!("retired-cloud-viewport");
            view.receive(cloud_frame, cx);
            assert_eq!(view.input.read(cx).value(cx),"keep-b");
            assert!(view.attachments.is_empty());
            let mut copies = 0;
            while let Ok(frame) = outgoing.try_recv() {
                if frame["ui"]=="recoverDraftAttachment" {
                    assert_eq!(frame["draftOrigin"]["profileScope"],"profile-a");
                    assert_eq!(frame["draftOrigin"]["text"],"upload-a-private");
                    assert_eq!(frame["attachment"],attachment);
                    copies += 1;
                }
            }
            assert_eq!(copies,2);
        }).unwrap();
    }
}
