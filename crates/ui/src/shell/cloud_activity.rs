//! Cloud chats' live status, whichever chat is open. Every open cloud
//! conversation (in front, in a tab, or left running in the background)
//! reports its agent's activity to the app state, the one place sidebar rows
//! and tabs read a chat's status from. A conversation whose agent is still
//! working, waiting on the user, or running background work it started
//! stays alive after the user moves to another chat, so its row keeps its
//! activity mark and shows "done" when the work ends instead of falling back
//! to the computer's state.
use super::cloud_conversation::CloudConversation;
use super::*;
use gpui::EntityId;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct CloudActivity {
    /// Each tracked conversation's workspace and its change and release
    /// watches.
    watches: HashMap<EntityId, (String, [Subscription; 2])>,
    /// Conversations whose agent is busy, kept alive until the turn and its
    /// background work end.
    busy: HashMap<EntityId, Entity<CloudConversation>>,
    /// Withdraws every report when the shell closes: its conversations'
    /// release watches no longer run then.
    teardown: Option<Subscription>,
}
impl CloudActivity {
    pub(super) fn busy_conversations(&self) -> impl Iterator<Item = &Entity<CloudConversation>> {
        self.busy.values()
    }

    /// The account changed: another account's chats stop reporting.
    pub(super) fn clear(&mut self) {
        self.busy.clear();
    }
}
impl ChatSurface {
    /// Report `view`'s activity now and on every change until it closes.
    pub(super) fn track_cloud_conversation(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        if self.chat.cloud_activity.watches.contains_key(&id) {
            return;
        }
        let mut title = view.read(cx).tab_title(cx);
        let mut brand = view.read(cx).tab_brand(None, cx);
        let changes = cx.observe(view, move |this, view, cx| {
            let next_title = view.read(cx).tab_title(cx);
            let next_brand = view.read(cx).tab_brand(None, cx);
            if next_title != title || next_brand != brand {
                title = next_title;
                brand = next_brand;
                cx.notify();
            }
            this.report_cloud_activity(&view, cx);
        });
        let release = cx.observe_release(view, move |this, view, cx| {
            this.chat.cloud_activity.watches.remove(&id);
            // Reports are kept by chat for the whole app, so a closed view
            // withdraws its report even after the account changed.
            let workspace = view.target.workspace.clone();
            this.local_state.update(cx, |state, cx| {
                if state.report_cloud_chat_activity(&workspace, id.as_u64(), None, false, cx) {
                    cx.notify();
                }
            });
        });
        let workspace = view.read(cx).target.workspace.clone();
        self.chat
            .cloud_activity
            .watches
            .insert(id, (workspace, [changes, release]));
        if self.chat.cloud_activity.teardown.is_none() {
            self.chat.cloud_activity.teardown = Some(cx.on_release(|this, cx| {
                let watches = std::mem::take(&mut this.chat.cloud_activity.watches);
                this.local_state.update(cx, |state, cx| {
                    let mut changed = false;
                    for (id, (workspace, _)) in watches {
                        changed |= state.report_cloud_chat_activity(
                            &workspace,
                            id.as_u64(),
                            None,
                            true,
                            cx,
                        );
                    }
                    if changed {
                        cx.notify();
                    }
                });
            }));
        }
        self.report_cloud_activity(view, cx);
    }

    fn report_cloud_activity(&mut self, view: &Entity<CloudConversation>, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let (workspace, report, in_scope) = {
            let conversation = view.read(cx);
            (
                conversation.target.workspace.clone(),
                conversation.live_activity(cx),
                self.cloud_scope_matches(&conversation.target, cx),
            )
        };
        // Background work the turn left running keeps the conversation too:
        // its row shows the work and settles when it ends.
        if in_scope && report.busy() {
            self.chat
                .cloud_activity
                .busy
                .entry(id)
                .or_insert_with(|| view.clone());
        } else {
            // Released once no tab or front view holds it either.
            self.chat.cloud_activity.busy.remove(&id);
        }
        if !in_scope {
            return;
        }
        // Only a conversation on screen sees its turn end.
        let in_front = matches!(self.chrome.route, Route::Chat)
            && self
                .chat
                .front
                .cloud()
                .is_some_and(|front| front.entity_id() == id);
        self.local_state.update(cx, |state, cx| {
            if state.report_cloud_chat_activity(&workspace, id.as_u64(), Some(report), in_front, cx)
            {
                cx.notify();
            }
        });
    }

    /// `view` came to the front: its chat's finished turn is seen.
    pub(super) fn mark_cloud_conversation_seen(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        let workspace = view.read(cx).target.workspace.clone();
        self.local_state.update(cx, |state, cx| {
            if state.mark_cloud_chat_seen(&workspace, cx) {
                cx.notify();
            }
        });
    }

    /// A conversation for `target` still running in the background, to
    /// bring back instead of opening a second one.
    pub(super) fn background_cloud_conversation(
        &self,
        target: &crate::state::CloudTarget,
        cx: &App,
    ) -> Option<Entity<CloudConversation>> {
        self.chat
            .cloud_activity
            .busy
            .values()
            .find(|view| {
                let current = &view.read(cx).target;
                current.subject == target.subject
                    && current.organization == target.organization
                    && current.workspace == target.workspace
                    && current.initial_session == target.initial_session
            })
            .cloned()
    }

    fn cloud_scope_matches(&self, target: &crate::state::CloudTarget, cx: &App) -> bool {
        let state = self.local_state.read(cx);
        state.cloud_user_id() == Some(target.subject.as_str())
            && state.cloud_organization_id() == target.organization.as_deref()
    }
}

/// The window's calls into its chat area (see `Shell::with_chat`).
impl Shell {
    pub(super) fn mark_cloud_conversation_seen(
        &mut self,
        view: &Entity<CloudConversation>,
        cx: &mut Context<Self>,
    ) {
        self.with_chat(cx, |chat, cx| chat.mark_cloud_conversation_seen(view, cx))
    }
}
