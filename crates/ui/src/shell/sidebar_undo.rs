use super::*;
use std::time::Instant;
use zuse_protocol::{AttentionPolicy, AttentionTarget};

const WINDOW: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(super) enum Change {
    Archive {
        chat: String,
        before: bool,
        after: bool,
    },
    Pin {
        chat: String,
        before: bool,
        after: bool,
        position: (Option<String>, Option<String>),
    },
    Attention {
        target: AttentionTarget,
        before: Option<AttentionPolicy>,
        after: String,
    },
}

pub(super) struct Undo {
    source: gpui::WeakEntity<Shell>,
    generation: u64,
    expires: Instant,
    change: Change,
}

impl Shell {
    pub(super) fn remember_sidebar_change(
        &mut self,
        change: Change,
        message: &'static str,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_undoing {
            return;
        }
        let undo = Undo {
            source: cx.entity().downgrade(),
            generation: self.state.read(cx).runtime_generation,
            expires: Instant::now() + WINDOW,
            change,
        };
        if let Some(owner) = self.sidebar_owner.clone() {
            cx.defer(move |cx| {
                let _ = owner.update(cx, |owner, cx| owner.show_sidebar_undo(undo, message, cx));
            });
        } else {
            self.show_sidebar_undo(undo, message, cx);
        }
    }

    fn show_sidebar_undo(&mut self, undo: Undo, message: &'static str, cx: &mut Context<Self>) {
        crate::toast::dismiss_by_key(cx, "sidebar-undo");
        let expires = undo.expires;
        self.sidebar_undo = Some(undo);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WINDOW).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .sidebar_undo
                    .as_ref()
                    .is_some_and(|undo| undo.expires == expires)
                {
                    this.sidebar_undo = None;
                    crate::toast::dismiss_by_key(cx, "sidebar-undo");
                }
            });
        })
        .detach();
        let owner = cx.entity().downgrade();
        crate::toast::undo_with_action(cx, message, move |_, cx| {
            let _ = owner.update(cx, |owner, cx| {
                owner.undo_sidebar_change(cx);
            });
        });
    }

    pub(super) fn undo_sidebar_change(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(owner) = self.sidebar_owner.clone() {
            let available = owner.upgrade().is_some_and(|owner| {
                owner
                    .read(cx)
                    .sidebar_undo
                    .as_ref()
                    .is_some_and(|undo| Instant::now() < undo.expires)
            });
            if available {
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |owner, cx| owner.undo_sidebar_change(cx));
                });
            }
            return available;
        }
        let Some(undo) = self.sidebar_undo.take() else {
            return false;
        };
        crate::toast::dismiss_by_key(cx, "sidebar-undo");
        if Instant::now() >= undo.expires {
            return false;
        }
        cx.defer(move |cx| {
            let _ = undo.source.update(cx, |source, cx| {
                if source.state.read(cx).runtime_generation != undo.generation {
                    return;
                }
                source.sidebar_undoing = true;
                match undo.change {
                    Change::Archive {
                        chat,
                        before,
                        after,
                    } => {
                        if source.state.read(cx).chat_is_archived(&chat) == after {
                            source.set_chat_archived(chat, before, cx);
                        }
                    }
                    Change::Pin {
                        chat,
                        before,
                        after,
                        position,
                    } => {
                        if source.active_sidebar_pins(cx).contains(&chat) == after {
                            source.set_chat_pinned(chat.clone(), before, cx);
                            if before
                                && let Some(profile) = source.active_sidebar_pin_profile_key(cx)
                            {
                                source.apply_sidebar_pin_change(
                                    profile,
                                    zuse_protocol::SidebarPinChange::Move {
                                        session_id: chat,
                                        after: position.0,
                                        before: position.1,
                                    },
                                    cx,
                                );
                            }
                        }
                    }
                    Change::Attention {
                        target,
                        before,
                        after,
                    } => {
                        // Wait for the original conditional write before restoring its predecessor.
                        // A newer choice or a scope switch cancels the inverse.
                        cx.spawn(async move |this, cx| {
                            for _ in 0..400 {
                                let done = this
                                    .update(cx, |source, cx| {
                                        let state = source.state.read(cx);
                                        if state.runtime_generation != undo.generation
                                            || state
                                                .attention_policy(&target)
                                                .map(|p| p.change_id())
                                                != Some(after.as_str())
                                        {
                                            return true;
                                        }
                                        if state.attention_change_is_pending(&target, &after) {
                                            return false;
                                        }
                                        source.restore_attention_policy(
                                            target.clone(),
                                            before.clone(),
                                            cx,
                                        );
                                        source.sidebar_undoing = false;
                                        true
                                    })
                                    .unwrap_or(true);
                                if done {
                                    return;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(50))
                                    .await;
                            }
                            let _ = this.update(cx, |source, cx| {
                                source.show_notice(
                                    crate::toast::ToastKind::Info,
                                    "Could not confirm Undo. Check the thread's latest state.",
                                    cx,
                                )
                            });
                        })
                        .detach();
                    }
                }
                source.sidebar_undoing = false;
                cx.notify();
            });
        });
        true
    }
}
