//! Named cloud repositories, using the same account-scoped catalog as the sidebar.
use super::*;
use serde_json::Value;
use zuse_protocol::presentation::repository_key;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CloudProjectChoice {
    pub(super) id: String,
    label: String,
    repository: Option<String>,
    pub(super) branch: String,
}

fn project_choices(rows: &[Value]) -> Vec<CloudProjectChoice> {
    let mut choices: Vec<_> = rows
        .iter()
        .filter(|row| row["canCreate"] != false)
        .filter_map(|row| {
            let id = row["projectId"]
                .as_str()
                .filter(|id| !id.trim().is_empty())?;
            let repository = row["repositoryIdentity"].as_str().map(str::to_owned);
            let label = row["displayName"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .or(repository.as_deref())
                .unwrap_or("Untitled project");
            Some(CloudProjectChoice {
                id: id.to_owned(),
                label: label.to_owned(),
                repository,
                branch: row["defaultBranch"]
                    .as_str()
                    .filter(|branch| !branch.trim().is_empty())
                    .unwrap_or("main")
                    .to_owned(),
            })
        })
        .collect();
    choices.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.id.cmp(&b.id)));
    choices
}

// Never guess by display name or silently use an unrelated repository.
fn matching_project(
    choices: &[CloudProjectChoice],
    repositories: &[&str],
) -> Option<CloudProjectChoice> {
    let keys: Vec<_> = repositories
        .iter()
        .filter_map(|r| repository_key(r))
        .collect();
    let mut matches = choices.iter().filter(|choice| {
        choice
            .repository
            .as_deref()
            .and_then(repository_key)
            .is_some_and(|key| keys.contains(&key))
    });
    let first = matches.next()?;
    matches.next().is_none().then(|| first.clone())
}

impl Shell {
    /// A catalog arriving after Cloud was selected can still resolve a new draft.
    /// Never replace an explicit choice or alter a saved automation on render.
    pub(super) fn resolve_automation_cloud_project(&mut self, cx: &App) {
        let needs_default = self.automations.editor.as_ref().is_some_and(|editor| {
            editor.record.is_none()
                && editor
                    .config
                    .cloud_machine
                    .as_ref()
                    .is_some_and(|m| m.project_id.is_empty())
        });
        if !needs_default {
            return;
        }
        if let Some(project) = self.default_automation_cloud_project(cx)
            && let Some(machine) = self
                .automations
                .editor
                .as_mut()
                .and_then(|e| e.config.cloud_machine.as_mut())
        {
            machine.project_id = project.id;
            machine.base_ref = project.branch;
        }
    }

    pub(super) fn default_automation_cloud_project(&self, cx: &App) -> Option<CloudProjectChoice> {
        let account = self.state.read(cx);
        if account.cloud_user_id().is_none() || account.cloud_organization_id().is_some() {
            return None;
        }
        let editor = self.automations.editor.as_ref()?;
        let state = if editor.host == crate::computers::LOCAL {
            self.state.clone()
        } else {
            self.computer_sources(cx)
                .into_iter()
                .find(|source| source.key == editor.host)?
                .data
                .client(cx)
        };
        let space = state
            .read(cx)
            .spaces
            .iter()
            .find(|space| space.id == editor.project)?;
        let repositories: Vec<_> = [
            space.remote_repository.as_deref(),
            space.repository_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let choices = project_choices(&self.state.read(cx).cloud_sidebar_projects(cx));
        matching_project(&choices, &repositories)
    }

    pub(super) fn render_automation_cloud_project(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = self.state.read(cx);
        if state.cloud_user_id().is_none() {
            return disabled_select(theme, "Sign in to Cloud in Settings");
        }
        if state.cloud_organization_id().is_some() {
            return disabled_select(theme, "Select your personal Cloud account");
        }
        let choices = project_choices(&state.cloud_sidebar_projects(cx));
        let current = self
            .automations
            .editor
            .as_ref()
            .and_then(|e| e.config.cloud_machine.as_ref())
            .map(|machine| machine.project_id.clone())
            .unwrap_or_default();
        let selected = choices.iter().position(|p| p.id == current);
        let placeholder = if state.cloud_sidebar_loading() {
            "Loading cloud projects…"
        } else if state.cloud_sidebar_error(cx).is_some() {
            "Couldn’t load cloud projects — retry"
        } else if !current.is_empty() && selected.is_none() {
            "Saved project unavailable — choose another"
        } else if choices.is_empty() {
            "Add a repository in Cloud settings"
        } else {
            "Choose a project…"
        };
        let offset = usize::from(selected.is_none());
        let mut options = Vec::new();
        if selected.is_none() {
            options.push(SelectOption::new(placeholder));
        }
        options.extend(choices.iter().map(|project| {
            let option = SelectOption::new(project.label.clone());
            match &project.repository {
                Some(repository) => option.detail(repository.clone()),
                None => option,
            }
        }));
        self.editor_select(
            theme,
            "cloud-project".into(),
            "Cloud project",
            options,
            selected.map(|i| i + offset).unwrap_or(0),
            move |this, index, _, cx| {
                let Some(project) = index.checked_sub(offset).and_then(|i| choices.get(i)) else {
                    this.state
                        .update(cx, |state, cx| state.retry_cloud_sidebar(cx));
                    return;
                };
                this.update_editor(cx, |e, _| {
                    if let Some(machine) = e.config.cloud_machine.as_mut()
                        && machine.project_id != project.id
                    {
                        machine.project_id = project.id.clone();
                        machine.base_ref = project.branch.clone();
                    }
                });
            },
            cx,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn choices_use_names_and_default_branches_and_filter_denied_projects() {
        let choices = project_choices(&[
            json!({"projectId":"internal-1", "displayName":"Website", "repositoryIdentity":"github.com/acme/web", "defaultBranch":"develop"}),
            json!({"projectId":"internal-2", "canCreate":false}),
            json!({"displayName":"Missing ID"}),
        ]);
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].label, "Website");
        assert_eq!(choices[0].id, "internal-1");
        assert_eq!(choices[0].branch, "develop");
    }

    #[test]
    fn default_requires_an_unambiguous_repository_match() {
        let mut choices = project_choices(&[
            json!({"projectId":"web", "displayName":"Web", "repositoryIdentity":"https://github.com/acme/web.git"}),
            json!({"projectId":"other", "displayName":"Web", "repositoryIdentity":"github.com/other/web"}),
        ]);
        let matched = matching_project(&choices, &["git@github.com:acme/web.git"]).unwrap();
        assert_eq!(matched.id, "web");
        assert_eq!(matched.branch, "main");
        assert!(matching_project(&choices, &["github.com/unknown/web"]).is_none());
        assert!(matching_project(&choices, &[]).is_none());
        choices.push(matched);
        assert!(matching_project(&choices, &["github.com/acme/web"]).is_none());
    }
}
