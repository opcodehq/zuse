//! Sending a new chat's first message to several models at once. The engine
//! starts a chat per model and owns the group from there.
use super::*;
use crate::state::EngineHandle;
use zuse_protocol::run_groups::{RunGroup, RunGroupPick, StartRunGroup};

impl Composer {
    /// Start a run group when the picker holds several models. `None`: this
    /// message goes to one model, as usual.
    pub(super) fn send_to_several(
        &mut self,
        engine: &EngineHandle,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let configs = self.pickers.read(cx).picked_configs(cx)?;
        let space_id = self.state.read(cx).selected_space_row()?.id.clone();
        let configs = match configs {
            Ok(configs) => configs,
            Err(message) => {
                self.failure = Some(message.into());
                self.failure_key = Some(self.current_key.clone());
                cx.notify();
                return Some(false);
            }
        };
        // A base picked for a new worktree holds for every candidate.
        let base = match self.pickers.read(cx).checkout_plan(cx) {
            crate::pickers::CheckoutPlan::NewWorktree { base } => base,
            _ => None,
        };
        let take = self.take_draft(text.to_owned(), true, cx);
        let appshots = take.captures().to_vec();
        let mut staged = take.files().to_vec();
        staged.extend(appshots.iter().map(|appshot| appshot.screenshot.clone()));
        let attached: Vec<u32> = take.files().iter().filter_map(|att| att.mention).collect();
        let text = zuse_protocol::attachment_mentions::demote_unattached_mentions(text, &attached);
        let text = crate::comments::with_comments(&text, &take.comments);
        let text = crate::context_items::with_contexts(&text, &take.contexts);
        let upload_ids: Vec<String> = staged
            .iter()
            .map(|_| uuid::Uuid::new_v4().to_string())
            .collect();
        let mut run_options = serde_json::Map::new();
        if crate::settings::current(cx).prompt_suggestions_enabled {
            run_options.insert(zuse_protocol::PROMPT_SUGGESTIONS_OPTION.into(), true.into());
        }
        let picks = configs
            .into_iter()
            .map(|config| RunGroupPick {
                chat_id: uuid::Uuid::new_v4().to_string(),
                config,
            })
            .collect();
        self.preview = None;
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.recall.reset();
        self.escape_presses.reset();
        self.failure = None;
        self.sending = true;
        cx.notify();

        let engine = engine.clone();
        let (epoch, scope) = (self.profile_epoch, self.profile_scope.clone());
        self.send_task = Some(cx.spawn(async move |this, cx| {
            let result: Result<RunGroup, String> = async {
                let executor = cx.background_executor().clone();
                let attachments = if staged.is_empty() {
                    Vec::new()
                } else {
                    let sent = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
                    uploads::for_chat(&executor, &engine, None, &staged, &upload_ids, sent).await?
                };
                let appshot_paths: HashMap<String, String> = staged
                    .iter()
                    .zip(&attachments)
                    .map(|(attachment, path)| (attachment.id.clone(), path.clone()))
                    .collect();
                let prompt = attachments::with_attachments(
                    &appshots::with_appshots(&text, &appshots, &appshot_paths),
                    &attachments,
                );
                let params = serde_json::to_value(StartRunGroup {
                    group_id: uuid::Uuid::new_v4().to_string(),
                    space_id,
                    prompt,
                    attachments,
                    base,
                    run_options,
                    picks,
                })
                .map_err(|error| error.to_string())?;
                let group = attachments::call_with_timeout(
                    &engine,
                    &executor,
                    methods::START_RUN_GROUP,
                    params,
                    std::time::Duration::from_secs(60),
                )
                .await?;
                serde_json::from_value(group).map_err(|error| error.to_string())
            }
            .await;
            this.update(cx, |composer, cx| {
                if composer.profile_epoch != epoch {
                    // The account changed meanwhile: the draft goes back to
                    // the one it was written in.
                    if composer.profile_scope == scope {
                        composer.sending = false;
                        if result.is_err() {
                            composer.return_draft(take, "", &[], None, cx);
                        }
                    } else {
                        let bin = composer.profile_drafts.entry(scope.clone()).or_default();
                        bin.sending = false;
                        if result.is_err() {
                            let recovered = bin.drafts.hand_back(take, "", &[]);
                            if bin.drafts.text("").is_empty() {
                                bin.drafts.save_text("", recovered);
                            }
                            composer.save_profile_drafts(&scope, cx);
                        }
                    }
                    cx.notify();
                    return;
                }
                composer.sending = false;
                match result {
                    Ok(group) => {
                        composer
                            .pickers
                            .update(cx, |pickers, cx| pickers.clear_picks(cx));
                        let lead = group.lead.clone();
                        composer.state.update(cx, |state, cx| {
                            state.run_groups.started(group);
                            // Someone who moved on meanwhile stays where they are.
                            if state.selected_chat.is_none() {
                                state.select_chat(Some(lead), cx);
                            }
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "run group send failed");
                        let reason = format!("Send failed: {error}");
                        composer.return_draft(take, "", &[], Some(reason.into()), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        Some(true)
    }
}
