//! The agent and model a prompt link asks for. They become this canvas's
//! picks once the lists say they are offered here, and never the remembered
//! defaults: a link must not change what the next chat starts with.
use zuse_protocol::prompt_link::linked_runs;

use super::run_selection::{Catalog, offered};
use super::*;

/// What a link asked for, waiting for the lists to load.
pub(super) struct PendingRun {
    agent: Option<String>,
    model: Option<String>,
    _lists: Subscription,
}

#[derive(Debug, PartialEq)]
enum Settled {
    /// The agent list, or this agent's models, aren't here yet.
    Waiting(Option<HarnessId>),
    Use(HarnessId, Option<String>),
    /// `name` isn't offered. The agent stays the linked one when it is.
    Missing {
        name: String,
        agent: Option<HarnessId>,
    },
}

fn settle(
    catalog: &Catalog,
    current: Option<HarnessId>,
    agent: Option<&str>,
    model: Option<&str>,
) -> Settled {
    let Some(list) = catalog.fresh_harnesses() else {
        return Settled::Waiting(None);
    };
    let wanted = match agent {
        Some(agent) => HarnessId::try_from(agent.to_owned()).ok(),
        None => current,
    };
    let label = |id: HarnessId| list.iter().find(|row| row.id == id).map(|row| &row.name);
    let offered = offered(list, false);
    let mut runs = wanted.map_or_else(Vec::new, |agent| linked_runs(agent, model));
    runs.retain(|run| offered.iter().any(|row| row.id == run.agent));
    let Some(first) = runs.first().map(|run| run.agent) else {
        let name = wanted.and_then(label).cloned();
        let asked = agent.or(model).unwrap_or_default();
        return Settled::Missing {
            name: name.unwrap_or_else(|| asked.to_owned()),
            agent: None,
        };
    };
    for run in runs {
        let Some(id) = run.model else {
            return Settled::Use(run.agent, None);
        };
        let models = match catalog.fresh_models(run.agent) {
            Loadable::Ready(models) => models,
            Loadable::Error(_) => continue,
            Loadable::Idle | Loadable::Loading => return Settled::Waiting(Some(run.agent)),
        };
        let found = if id.ends_with('/') {
            models.iter().find(|row| row.id.starts_with(&id))
        } else {
            zuse_protocol::cloud_catalog::resolve_model(run.agent, models, &id)
        };
        if let Some(found) = found {
            return Settled::Use(run.agent, Some(found.id.clone()));
        }
    }
    Settled::Missing {
        name: model
            .map(str::to_owned)
            .or_else(|| label(first).cloned())
            .unwrap_or_default(),
        agent: Some(first),
    }
}

impl Pickers {
    /// Head this new chat to the run a link names.
    pub(crate) fn use_linked_run(
        &mut self,
        agent: Option<String>,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.linked_run = None;
        if agent.is_none() && model.is_none() {
            return;
        }
        self.linked_run = Some(PendingRun {
            agent,
            model,
            _lists: cx.observe(&cx.entity(), |this, _, cx| this.settle_linked_run(cx)),
        });
        self.ensure_harnesses(false, cx);
        self.settle_linked_run(cx);
    }

    fn settle_linked_run(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &self.linked_run else {
            return;
        };
        if self.edits_saved_choice(cx) || self.cloud_launch_frozen() {
            self.linked_run = None;
            return;
        }
        let settled = settle(
            &self.catalog(cx),
            self.selection(cx).harness,
            run.agent.as_deref(),
            run.model.as_deref(),
        );
        let (agent, model) = match settled {
            Settled::Waiting(agent) => {
                if let Some(agent) = agent {
                    self.ensure_models(agent, false, cx);
                }
                return;
            }
            Settled::Use(agent, model) => (Some(agent), model),
            Settled::Missing { name, agent } => {
                let notice = tr(cx, |l| {
                    msg::native::prompt_link_unavailable(l, name.as_str())
                });
                crate::toast::show(cx, crate::toast::ToastKind::Info, notice);
                (agent, None)
            }
        };
        self.linked_run = None;
        if let Some(agent) = agent {
            self.config.harness = Some(agent);
            self.config.model = model;
            self.config.reasoning = None;
            self.ensure_models(agent, false, cx);
        }
        cx.notify();
    }

    /// Where a link's repository runs on this computer: its checkout, or the
    /// offer to clone it or choose its folder.
    pub(crate) fn open_linked_repository(
        &mut self,
        repository: crate::state::MissingRepository,
        cx: &mut Context<Self>,
    ) {
        let device = self.state.read(cx).local_device_id.clone();
        self.pick_repository(repository, device, cx);
    }

    /// The project, agent and model of the chat in front, for a link to it.
    /// An agent only this computer has is left out.
    pub(crate) fn describe_in_link(
        &self,
        link: &mut zuse_protocol::prompt_link::PromptLink,
        cx: &App,
    ) {
        link.repository = self.target_repository(cx).and_then(|repository| {
            zuse_protocol::prompt_link::LinkedRepository::read(&repository.clone_url)
        });
        let run = self.resolved(cx);
        if let Some(agent) = run
            .harness
            .and_then(zuse_protocol::prompt_link::shared_agent)
        {
            link.agent = Some(agent.into());
            link.model = run.model;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pickers::tests::{bare_model, descriptor};

    fn picker(cx: &mut gpui::TestAppContext) -> Entity<Pickers> {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let state = cx.new(|_| AppState::new());
        let picker = cx.new(|cx| Pickers::new(state, cx));
        picker.update(cx, |picker, _| {
            picker.harnesses = Loadable::Ready(vec![
                descriptor(HarnessId::ClaudeCode, "Claude Code"),
                descriptor(HarnessId::Codex, "Codex"),
                descriptor(HarnessId::Zuse, "Zuse"),
            ]);
            picker.defaults.remember_harness(HarnessId::ClaudeCode);
        });
        picker
    }

    fn link(picker: &Entity<Pickers>, agent: &str, model: &str, cx: &mut gpui::TestAppContext) {
        let some = |name: &str| (!name.is_empty()).then(|| name.to_owned());
        picker.update(cx, |picker, cx| {
            picker.use_linked_run(some(agent), some(model), cx)
        });
    }

    fn models(
        picker: &Entity<Pickers>,
        agent: HarnessId,
        ids: &[&str],
        cx: &mut gpui::TestAppContext,
    ) {
        let rows = ids.iter().map(|id| bare_model(id, id)).collect();
        picker.update(cx, |picker, cx| {
            picker.apply_model_catalog(agent, Loadable::Ready(rows), cx)
        });
        cx.run_until_parked();
    }

    fn drafted(
        picker: &Entity<Pickers>,
        cx: &mut gpui::TestAppContext,
    ) -> (Option<HarnessId>, Option<String>) {
        picker.read_with(cx, |picker, _| {
            (picker.config.harness, picker.config.model.clone())
        })
    }

    #[gpui::test]
    fn a_linked_run_waits_for_its_models_and_leaves_the_defaults(cx: &mut gpui::TestAppContext) {
        let picker = picker(cx);
        link(&picker, "codex", "gpt-6", cx);
        assert_eq!(
            drafted(&picker, cx),
            (None, None),
            "its models aren't here yet"
        );
        // Codex runs through the Zuse agent here.
        models(
            &picker,
            HarnessId::Zuse,
            &["managed/a", "chatgpt/gpt-6"],
            cx,
        );
        let wanted = (Some(HarnessId::Zuse), Some("chatgpt/gpt-6".to_owned()));
        assert_eq!(drafted(&picker, cx), wanted);
        picker.read_with(cx, |picker, _| {
            assert_eq!(picker.defaults.harness, Some(HarnessId::ClaudeCode));
            assert!(picker.defaults.model_for(HarnessId::Zuse).is_none());
        });
    }

    #[gpui::test]
    fn what_is_missing_falls_back_to_the_default(cx: &mut gpui::TestAppContext) {
        let picker = picker(cx);
        for agent in ["cursor", "no such agent"] {
            link(&picker, agent, "auto", cx);
            assert_eq!(drafted(&picker, cx), (None, None), "{agent}");
        }
        models(&picker, HarnessId::ClaudeCode, &["claude-opus-5"], cx);
        link(&picker, "claude-code", "claude-opus-99", cx);
        assert_eq!(drafted(&picker, cx), (Some(HarnessId::ClaudeCode), None));
    }

    #[gpui::test]
    fn a_pick_made_while_waiting_wins(cx: &mut gpui::TestAppContext) {
        let picker = picker(cx);
        link(&picker, "codex", "gpt-6", cx);
        picker.update(cx, |picker, cx| {
            picker.pick_harness(HarnessId::ClaudeCode, cx)
        });
        models(&picker, HarnessId::Zuse, &["chatgpt/gpt-6"], cx);
        assert_eq!(drafted(&picker, cx), (Some(HarnessId::ClaudeCode), None));
    }
}
