//! Picking several models for a new chat's first message.
use super::*;
use zuse_protocol::run_groups::MAX_CANDIDATES;

/// One pick. The same model on two accounts is two picks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pick {
    harness: HarnessId,
    model: String,
    account: Option<String>,
}

/// Add or remove a pick. The last one stays, and a full list takes no more.
fn toggled(picks: &[Pick], pick: Pick) -> Vec<Pick> {
    let mut next: Vec<Pick> = picks
        .iter()
        .filter(|other| **other != pick)
        .cloned()
        .collect();
    if next.len() == picks.len() && next.len() < MAX_CANDIDATES {
        next.push(pick);
    } else if next.is_empty() {
        next = picks.to_vec();
    }
    next
}

impl Pickers {
    /// A run needs a worktree per model, so a new chat in a Git project on
    /// the connected computer.
    pub(super) fn can_compare(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        state.run_groups.ready
            && state.selected_chat.is_none()
            && !self.is_settings_model()
            && !self.is_automation()
            && self.cloud.task_binding.is_none()
            && !self.cloud_models_active(cx)
            && state.selected_space_row().is_some_and(|space| {
                space.git_detected
                    && state.local_device_id.as_deref() == Some(space.device_id.as_str())
            })
    }

    /// The picks while the picker compares models.
    pub(super) fn compared(&self, cx: &App) -> Option<&[Pick]> {
        self.picks.as_deref().filter(|_| self.can_compare(cx))
    }

    fn pick_of(row: &ModelRowData) -> Pick {
        Pick {
            harness: row.harness,
            model: row.model.id.clone(),
            account: row.account_id.clone(),
        }
    }

    pub(super) fn set_comparing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.picks = on
            .then(|| {
                let listed = self
                    .model_rows(cx)
                    .iter()
                    .find(|row| self.row_is_selected(row, cx))
                    .map(Self::pick_of);
                let selection = self.selection(cx);
                let current = selection.harness.zip(selection.model.map(|m| m.id.clone()));
                listed.or(current.map(|(harness, model)| Pick {
                    harness,
                    model,
                    account: None,
                }))
            })
            .flatten()
            .map(|pick| vec![pick]);
        cx.notify();
    }

    /// Whether the row wears the check: picked while comparing, else selected.
    pub(super) fn row_is_chosen(&self, row: &ModelRowData, cx: &App) -> bool {
        match self.compared(cx) {
            Some(picks) => picks.contains(&Self::pick_of(row)),
            None => self.row_is_selected(row, cx),
        }
    }

    /// Every pick is taken, so only the picked rows still answer a click.
    pub(super) fn picks_full(&self, cx: &App) -> bool {
        self.compared(cx)
            .is_some_and(|picks| picks.len() >= MAX_CANDIDATES)
    }

    pub(super) fn flip_pick(&mut self, row: &ModelRowData, cx: &mut Context<Self>) {
        if let Some(picks) = &self.picks {
            self.picks = Some(toggled(picks, Self::pick_of(row)));
            cx.notify();
        }
    }

    pub(crate) fn clear_picks(&mut self, cx: &mut Context<Self>) {
        self.picks = None;
        cx.notify();
    }

    /// The picker closed: one pick left is the chat's model.
    pub(super) fn settle_picks(&mut self, cx: &mut Context<Self>) {
        if self.picks.as_ref().is_none_or(|picks| picks.len() > 1) {
            return;
        }
        let Some(pick) = self.picks.take().and_then(|mut picks| picks.pop()) else {
            return;
        };
        if self.selection(cx).harness != Some(pick.harness) {
            self.pick_harness(pick.harness, cx);
        }
        if let Some(account) = pick.account {
            self.select_account(pick.harness, account, cx);
        }
        if self.selection(cx).model.map(|m| m.id.as_str()) != Some(pick.model.as_str()) {
            self.pick_model(pick.model, cx);
        }
    }

    /// What the composer's chip shows while several models are picked: how
    /// many, and the first one's mark.
    pub(super) fn picks_chip(&self, cx: &App) -> Option<(usize, HarnessId, String)> {
        let picks = self.compared(cx).filter(|picks| picks.len() > 1)?;
        let first = picks.first()?;
        Some((picks.len(), first.harness, first.model.clone()))
    }

    /// The config each picked model's chat starts with, when the next message
    /// goes to several. An error names a pick that can no longer run.
    pub(crate) fn picked_configs(&self, cx: &App) -> Option<Result<Vec<ChatConfig>, String>> {
        let picks = self.compared(cx).filter(|picks| picks.len() > 1)?;
        Some(
            picks
                .iter()
                .map(|pick| {
                    self.pick_config(pick, cx).ok_or_else(|| {
                        let name = model_name(&pick.model);
                        crate::localization::message(cx, |l| {
                            zuse_i18n::messages::native::run_group_model_unavailable(
                                l,
                                name.as_str(),
                            )
                        })
                    })
                })
                .collect(),
        )
    }

    fn pick_config(&self, pick: &Pick, cx: &App) -> Option<ChatConfig> {
        let selection = self.selection(cx);
        let current = selection.harness == Some(pick.harness)
            && selection.model.is_some_and(|model| model.id == pick.model)
            && pick
                .account
                .as_ref()
                .is_none_or(|id| self.effective_account_id(pick.harness, cx).as_ref() == Some(id));
        if current {
            return self.resolved(cx).chat_config();
        }
        // The pick as the draft's own model, with the settings remembered for it.
        let draft = DraftConfig {
            harness: Some(pick.harness),
            model: Some(pick.model.clone()),
            reasoning: None,
            revalidate_local_model: false,
            ..self.config.clone()
        };
        let account = pick.account.clone().map(|id| (pick.harness, id));
        let sources = run_selection::Sources {
            draft: &draft,
            account: account.as_ref(),
            ..self.sources(cx)
        };
        let selection = run_selection::select(sources, self.catalog(cx));
        selection.model?;
        selection.resolved().chat_config()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(model: &str, account: Option<&str>) -> Pick {
        Pick {
            harness: HarnessId::ClaudeCode,
            model: model.into(),
            account: account.map(str::to_owned),
        }
    }

    #[test]
    fn picks_toggle_keep_one_and_stop_at_the_limit() {
        let one = vec![pick("a", None)];
        assert_eq!(toggled(&one, pick("a", None)), one);
        let two = toggled(&one, pick("a", Some("work")));
        assert_eq!(two.len(), 2);
        assert_eq!(toggled(&two, pick("a", Some("work"))), one);
        let mut full = one;
        for model in ["b", "c", "d", "e"] {
            full = toggled(&full, pick(model, None));
        }
        assert_eq!(full.len(), MAX_CANDIDATES);
        assert_eq!(toggled(&full, pick("f", None)), full);
    }
}
