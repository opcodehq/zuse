//! What the unified onboarding (`crate::onboarding`) borrows from this panel:
//! one section at a time (GitHub and repositories, or agent accounts), the
//! connected repositories for the first task, and the `StartChat` request
//! the first task sends. The flow itself lives in `crate::onboarding`.
use super::*;
use crate::onboarding::look;

/// Where GitHub stands for onboarding's Connect GitHub step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GithubStep {
    /// The first GitHub read hasn't answered yet.
    Loading,
    /// This server has no GitHub App, or someone else manages it here.
    Unavailable,
    /// Nothing connected yet.
    Connect,
    /// A GitHub sign-in or install is under way.
    Waiting,
    Connected,
}

/// What this workspace's cloud setup already has, from loaded account state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloudSetup {
    pub loaded: bool,
    pub github: bool,
    pub repositories: usize,
    pub agents: bool,
}

impl RepositoryPanel {
    /// Shows one section on its own while onboarding embeds this panel
    /// (`Repositories` or `Agents`); `None` returns to the host's page.
    pub fn set_onboarding_section(&mut self, section: Option<CloudPage>, cx: &mut Context<Self>) {
        if self.onboarding_section != section {
            self.onboarding_section = section;
            self.picker = false;
            cx.notify();
        }
    }
    pub(super) fn onboarding_section(&self) -> Option<CloudPage> {
        self.onboarding_section
    }
    /// GitHub, repositories and agent accounts as they stand now.
    pub fn cloud_setup(&self) -> CloudSetup {
        CloudSetup {
            loaded: self.loaded && self.github.is_some(),
            github: self.github_connected(),
            repositories: self.projects.len(),
            agents: self.agents.any_connected(),
        }
    }
    /// A first cloud chat needs a repository and an agent account.
    pub(super) fn setup_ready(&self) -> bool {
        self.github_connected() && !self.projects.is_empty() && self.agents.any_connected()
    }
    /// The first setup page still missing, for "Continue setup".
    pub(super) fn first_missing_page(&self) -> CloudPage {
        if !self.github_connected() || self.projects.is_empty() {
            CloudPage::Repositories
        } else {
            CloudPage::Agents
        }
    }
    /// The connected repositories a first task can start on, newest first.
    pub fn first_task_repositories(&self) -> Vec<FirstChatRepository> {
        let mut projects: Vec<&CloudProject> = self.projects.iter().collect();
        projects.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        projects
            .into_iter()
            .map(|p| FirstChatRepository {
                project_id: p.project_id.clone(),
                repository_identity: p.repository_identity.clone(),
                repository_url: p.repository_url.clone(),
                display_name: p.display_name.clone(),
                default_branch: p.default_branch.clone(),
            })
            .collect()
    }
    /// Where GitHub stands, for onboarding's primary action.
    pub fn github_step(&self) -> GithubStep {
        if self.github_connected() {
            return GithubStep::Connected;
        }
        if self.github_operation.is_some()
            || self.pending.values().any(|p| p.kind == "github-install")
        {
            return GithubStep::Waiting;
        }
        match &self.github {
            None => GithubStep::Loading,
            Some(github) if !github.configured || !self.can_manage() => GithubStep::Unavailable,
            Some(_) => GithubStep::Connect,
        }
    }
    /// Starts connecting GitHub (installing the app) from onboarding.
    pub fn connect_github(&mut self, cx: &mut Context<Self>) {
        if !self.repository_busy() && self.can_manage() {
            self.error = None;
            self.call(
                "github-install",
                methods::CLOUD_GITHUB_INSTALL,
                json!({}),
                cx,
            );
            cx.notify();
        }
    }
    /// Repositories ticked in onboarding's list and not yet added.
    pub fn chosen_repositories(&self) -> usize {
        let connected = self.connected_repositories();
        self.selected
            .iter()
            .filter(|name| !connected.contains(&name.to_lowercase()))
            .count()
    }
    /// Adds the ticked repositories.
    pub fn add_chosen_repositories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connected = self.connected_repositories();
        let names: Vec<String> = self
            .selected
            .iter()
            .filter(|name| !connected.contains(&name.to_lowercase()))
            .cloned()
            .collect();
        self.add_repositories(names, window, cx);
    }
    /// Ticks a repository as onboarding's list does. For fixtures.
    #[doc(hidden)]
    pub fn fixture_choose(&mut self, name: &str, cx: &mut Context<Self>) {
        self.toggle_choice(name.to_owned(), cx);
    }
    /// Repositories are being added or the list is being read.
    /// The last repository action failed and its error is showing.
    pub fn repositories_failed(&self) -> bool {
        self.error.is_some()
    }
    pub fn repositories_busy(&self) -> bool {
        self.repository_busy() || !self.adding.is_empty()
    }

    /// Onboarding's Choose repositories section: a search field over one
    /// card of repositories to tick, then how many are chosen and where
    /// GitHub access is managed. Until GitHub is connected only its sign-in
    /// progress shows; the step's primary button connects it.
    pub(super) fn onboarding_repositories(&mut self, cx: &mut Context<Self>) -> Div {
        let mut body = column().w_full().gap(px(12.));
        if let Some(rows) = self.github_operation_rows(cx) {
            body = body.child(look::card(vec![rows.into_any_element()]));
        }
        let Some(github) = self.github.as_ref().filter(|_| self.github_connected()) else {
            match self.github.as_ref() {
                Some(github) if !github.configured => {
                    body = body.child(look::note(
                        "GitHub isn't set up on this server yet. You can skip this for now.",
                    ))
                }
                Some(_) if !self.can_manage() => {
                    body = body.child(look::note(
                        "An owner or admin connects GitHub for this workspace.",
                    ))
                }
                _ => {}
            }
            if let Some(error) = &self.error {
                body = body.child(look::error(error.clone()));
            }
            return body;
        };
        let query = self.search.read(cx).value(cx);
        let connected = self.connected_repositories();
        let mut repositories: Vec<&GithubRepository> = github
            .repositories
            .iter()
            .filter(|r| {
                query.trim().is_empty()
                    || super::repository_palette::fuzzy(query.trim(), &r.name_with_owner).is_some()
            })
            .collect();
        repositories.sort_by(|a, b| {
            let added =
                |r: &GithubRepository| connected.contains(&r.name_with_owner.to_lowercase());
            added(b)
                .cmp(&added(a))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        let manage = github.installations.first().map(installation_url_for);
        let total = github.repositories.len();
        let can_manage = self.can_manage();
        let mut rows = Vec::new();
        for (index, repository) in repositories.iter().enumerate() {
            let name = repository.name_with_owner.clone();
            let key = name.to_lowercase();
            let added = connected.contains(&key);
            let adding = self.adding.contains(&key);
            let chosen = added || self.selected.contains(&name);
            let label = if adding {
                "Adding…"
            } else if added {
                "Added"
            } else if repository.is_private {
                "Private"
            } else {
                ""
            };
            let toggle = name.clone();
            rows.push(
                div()
                    .id(("onboarding-repository", index))
                    .role(Role::CheckBox)
                    .aria_label(SharedString::from(name.clone()))
                    .aria_toggled(if chosen {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .tab_index(if added { -1 } else { 0 })
                    .w_full()
                    .h(px(44.))
                    .flex_none()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(index > 0, |v| v.border_t_1().border_color(look::hairline()))
                    .when(!added && can_manage, |v| {
                        v.cursor_pointer()
                            .hover(|v| v.bg(s::frame_bg().opacity(0.6)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_choice(toggle.clone(), cx)
                            }))
                    })
                    .child(look::checkbox(chosen, added))
                    .child(icon("site-github").size(px(14.)).text_color(look::muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(14.))
                            .text_color(look::text())
                            .child(name),
                    )
                    .when(!label.is_empty(), |v| {
                        v.child(
                            div()
                                .flex_none()
                                .text_size(px(12.))
                                .text_color(look::muted())
                                .child(label),
                        )
                    })
                    .into_any_element(),
            );
        }
        let list = if rows.is_empty() {
            look::card(vec![
                div()
                    .py(px(20.))
                    .flex()
                    .justify_center()
                    .child(look::note(if total == 0 {
                        "No repositories yet. Give Zuse access to some on GitHub."
                    } else {
                        "No repositories match."
                    }))
                    .into_any_element(),
            ])
        } else {
            look::card(vec![
                div()
                    .id("onboarding-repository-list")
                    .w_full()
                    .max_h(px(352.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows)
                    .into_any_element(),
            ])
        };
        let chosen = self.chosen_repositories();
        let summary = if chosen > 0 {
            format!("{chosen} selected")
        } else if !self.projects.is_empty() {
            format!("{} added", self.projects.len())
        } else {
            String::new()
        };
        let loading = self.pending.values().any(|p| p.kind == "github");
        body.child(
            look::field()
                .child(icon("magnifer").size(px(14.)).text_color(look::muted()))
                .child(div().flex_1().min_w_0().child(self.search.clone())),
        )
        .child(list)
        .child(
            div()
                .w_full()
                .min_h(px(28.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(look::note(summary)),
                )
                .child(
                    div()
                        .flex_none()
                        .mr(px(-8.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child(
                            footer_action(
                                "onboarding-refresh-github",
                                "refresh",
                                if loading {
                                    "Checking…"
                                } else {
                                    "Check again"
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_repositories(cx))),
                        )
                        .when_some(manage, |v, url| {
                            v.child(div().w(px(1.)).h(px(14.)).bg(look::hairline()))
                                .child(
                                    footer_action(
                                        "onboarding-manage-github",
                                        "arrow-up-right",
                                        "Manage GitHub access",
                                    )
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                                )
                        }),
                ),
        )
        .when_some(self.error.clone(), |v, error| v.child(look::error(error)))
    }

    pub fn first_task_image(&self) -> ImageReadiness {
        self.image_readiness()
    }
}

/// The repository a first chat opens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirstChatRepository {
    pub project_id: String,
    pub repository_identity: String,
    pub repository_url: String,
    pub display_name: String,
    pub default_branch: String,
}

/// Asks the host to start a new chat: on Cloud with `repository` when one is
/// given, otherwise a plain new chat. `prompt` is drafted into the composer.
#[derive(Clone, Debug, Default)]
pub struct StartChat {
    pub repository: Option<FirstChatRepository>,
    pub image: super::ImageReadiness,
    pub prompt: Option<String>,
}

fn installation_url_for(install: &zuse_protocol::cloud_projects::GithubInstallation) -> String {
    super::presentation::installation_url(install)
}

/// A quiet icon-and-label action in the row under the repository list.
fn footer_action(
    id: &'static str,
    glyph: &'static str,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .group(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(look::muted())
        .hover(|v| v.text_color(look::text()).bg(look::hairline()))
        .child(
            icon(glyph)
                .flex_none()
                .size(px(13.))
                .text_color(look::muted())
                .group_hover(id, |v| v.text_color(look::text())),
        )
        .child(label)
}
