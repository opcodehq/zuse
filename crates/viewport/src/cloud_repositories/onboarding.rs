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

/// Where this person's own GitHub link stands, for onboarding's Link your
/// GitHub step. The workspace's installation is someone else's; this is
/// the identity cloud chats push and open pull requests as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GithubLinkStep {
    /// The first GitHub read hasn't answered yet.
    Loading,
    /// This server has no GitHub App.
    Unavailable,
    /// Not linked yet.
    Link,
    /// A GitHub sign-in is under way.
    Waiting,
    Linked,
}

/// This person's GitHub link and what it reaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubIdentityLink {
    pub step: GithubLinkStep,
    /// The linked GitHub login.
    pub login: Option<String>,
    /// GitHub accounts the workspace's repositories belong to.
    pub organizations: Vec<String>,
    /// The workspace's repositories.
    pub repositories: usize,
    /// How many of them this person's GitHub can reach (or, before the
    /// workspace has any, how many repositories the link reaches at all).
    pub reachable: usize,
}

impl GithubIdentityLink {
    /// "acme", "acme and globex", "acme and 2 others".
    pub fn organizations_label(&self) -> Option<String> {
        match self.organizations.as_slice() {
            [] => None,
            [one] => Some(one.clone()),
            [one, two] => Some(format!("{one} and {two}")),
            [one, rest @ ..] => Some(format!("{one} and {} others", rest.len())),
        }
    }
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
    /// This person's own GitHub link, read from the catalog's `user`, and
    /// which of the workspace's repositories it reaches.
    pub fn github_identity(&self) -> GithubIdentityLink {
        let github = self.github.as_ref();
        let login = github
            .and_then(|g| g.user.as_ref())
            .map(|u| u.login.clone());
        let step = if login.is_some() {
            GithubLinkStep::Linked
        } else if self.github_operation.is_some()
            || self.pending.values().any(|p| p.kind == "github-install")
        {
            GithubLinkStep::Waiting
        } else {
            match github {
                None => GithubLinkStep::Loading,
                Some(github) if !github.configured => GithubLinkStep::Unavailable,
                Some(_) => GithubLinkStep::Link,
            }
        };
        let identity = |p: &CloudProject| {
            p.repository_identity
                .trim_start_matches("github.com/")
                .to_lowercase()
        };
        // Until this person links, the catalog lists no installations: the
        // workspace's repositories still name their owners.
        let mut organizations: Vec<String> = Vec::new();
        let owners = github
            .into_iter()
            .flat_map(|g| g.installations.iter().map(|i| i.account_login.clone()))
            .chain(self.projects.iter().filter_map(|p| {
                let name = p.repository_identity.trim_start_matches("github.com/");
                name.split_once('/').map(|(owner, _)| owner.to_owned())
            }));
        for owner in owners {
            if !owner.is_empty()
                && !organizations
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&owner))
            {
                organizations.push(owner);
            }
        }
        let reachable: Vec<String> = github
            .map(|g| {
                g.repositories
                    .iter()
                    .map(|r| r.name_with_owner.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let repositories = self.projects.len();
        let reachable = if repositories == 0 {
            reachable.len()
        } else {
            self.projects
                .iter()
                .filter(|p| reachable.contains(&identity(p)))
                .count()
        };
        GithubIdentityLink {
            step,
            login,
            organizations,
            repositories,
            reachable,
        }
    }
    /// Starts linking this person's own GitHub: the same GitHub sign-in the
    /// Connect GitHub button starts. Members may link their identity to the
    /// workspace's existing installation; only owners and admins add one.
    pub fn link_github(&mut self, cx: &mut Context<Self>) {
        let busy = self.github_operation.is_some()
            || self.pending.values().any(|p| {
                matches!(
                    p.kind,
                    "github-install" | "github-select" | "github-confirm" | "github-cancel"
                )
            });
        let linked = self.github.as_ref().is_some_and(|g| g.user.is_some());
        if busy || linked || self.owner.is_none() {
            return;
        }
        self.error = None;
        self.call(
            "github-install",
            methods::CLOUD_GITHUB_INSTALL,
            json!({}),
            cx,
        );
        cx.notify();
    }
    /// Shows onboarding's Link your GitHub step in place of this panel.
    pub fn set_onboarding_link(&mut self, link: bool, cx: &mut Context<Self>) {
        if self.onboarding_link != link {
            self.onboarding_link = link;
            cx.notify();
        }
    }
    /// A GitHub sign-in waiting in the browser, as Connect GitHub leaves it.
    /// For fixtures.
    #[doc(hidden)]
    pub fn fixture_github_waiting(&mut self, cx: &mut Context<Self>) {
        self.github_operation = Some(json!({
            "operationId": "00000000-0000-4000-8000-000000000000",
            "state": "authorizing",
            "expiresAt": 4_102_444_800_000_i64,
            "url": "https://github.com/login/oauth/authorize",
        }));
        cx.notify();
    }
    /// Shows a GitHub connection waiting for the browser's code, as after
    /// the browser chose an account. For review fixtures.
    #[doc(hidden)]
    pub fn fixture_github_confirming(&mut self, cx: &mut Context<Self>) {
        self.github_operation = Some(json!({
            "operationId": "00000000-0000-4000-8000-000000000000",
            "state": "confirming",
            "expiresAt": 4_102_444_800_000_i64,
            "user": {"login": "octo-dev"},
        }));
        cx.notify();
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
        // A plain wait in the browser is the primary button's to show,
        // except when adding another account once GitHub is connected.
        if (!self.github_waiting_in_browser() || self.github_connected())
            && let Some(rows) = self.github_operation_rows(cx)
        {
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
        // The step's primary button already counts what is ticked.
        let summary = if chosen > 0 {
            String::new()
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
                                if loading { "Refreshing…" } else { "Refresh" },
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_repositories(cx))),
                        )
                        // Another account or organization: the browser walks
                        // through installing on it and comes back here.
                        .when(can_manage && self.github_operation.is_none(), |v| {
                            v.child(div().w(px(1.)).h(px(14.)).bg(look::hairline()))
                                .child(
                                    footer_action(
                                        "onboarding-add-github-account",
                                        "plus",
                                        "Add organization",
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.connect_github(cx)),
                                    ),
                                )
                        })
                        .when_some(manage, |v, url| {
                            v.child(div().w(px(1.)).h(px(14.)).bg(look::hairline()))
                                .child(
                                    footer_action(
                                        "onboarding-manage-github",
                                        "arrow-up-right",
                                        "Manage access",
                                    )
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                                )
                        }),
                ),
        )
        .when_some(self.error.clone(), |v, error| v.child(look::error(error)))
    }

    /// Onboarding's Link your GitHub section: one card. Before linking it
    /// names whose repositories cloud chats work on; once linked, who is
    /// linked and which of the workspace's repositories that reaches. The
    /// step's primary button starts the link.
    pub(super) fn onboarding_github_link(&mut self, cx: &mut Context<Self>) -> Div {
        let link = self.github_identity();
        let mut body = column().w_full().gap(px(12.));
        // Choosing an installation or typing a code still needs its rows;
        // a plain wait in the browser is the primary button's to show.
        if !self.github_waiting_in_browser()
            && let Some(rows) = self.github_operation_rows(cx)
        {
            body = body.child(look::card(vec![rows.into_any_element()]));
        }
        if link.step == GithubLinkStep::Unavailable {
            return body.child(look::note(
                "GitHub isn't set up on this server yet. You can skip this for now.",
            ));
        }
        let reachable: Vec<String> = self
            .github
            .as_ref()
            .map(|g| {
                g.repositories
                    .iter()
                    .map(|r| r.name_with_owner.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let mut projects: Vec<(String, bool)> = self
            .projects
            .iter()
            .map(|p| {
                let name = p
                    .repository_identity
                    .trim_start_matches("github.com/")
                    .to_owned();
                let reaches = reachable.contains(&name.to_lowercase());
                (name, reaches)
            })
            .collect();
        projects.sort_by(|a, b| a.0.cmp(&b.0));
        let count = |n: usize| match n {
            1 => "1 repository".to_owned(),
            n => format!("{n} repositories"),
        };
        let card =
            match link
                .login
                .as_ref()
                .filter(|_| link.step == GithubLinkStep::Linked)
            {
                None => {
                    // Whose repositories, and which: "opcodehq", "3 repositories
                    // · web, zkit, zuse".
                    let org = link
                        .organizations_label()
                        .unwrap_or_else(|| "GitHub".into());
                    let names: Vec<&str> = projects
                        .iter()
                        .map(|(name, _)| name.rsplit('/').next().unwrap_or(name))
                        .collect();
                    let description = match projects.len() {
                        0 => "Your workspace's repositories".to_owned(),
                        n => format!("{} · {}", count(n), names.join(", ")),
                    };
                    look::card(vec![
                        look::list_row(
                            true,
                            Some(look::glyph_tile("site-github").into_any_element()),
                            org,
                            description,
                            None,
                        )
                        .into_any_element(),
                    ])
                }
                Some(login) => {
                    let summary = if link.repositories == 0 {
                        count(link.reachable)
                    } else {
                        format!("{} of {}", link.reachable, count(link.repositories))
                    };
                    let initial = login
                        .chars()
                        .next()
                        .map(|c| c.to_uppercase().to_string())
                        .unwrap_or_default();
                    let avatar = look::tile(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child(initial),
                    );
                    let check = icon("check-circle-filled")
                        .size(px(16.))
                        .text_color(crate::cloud_settings::kit::accent());
                    let mut rows = vec![
                        look::list_row(
                            true,
                            Some(avatar.into_any_element()),
                            format!("@{login}"),
                            summary,
                            Some(check.into_any_element()),
                        )
                        .into_any_element(),
                    ];
                    const SHOWN: usize = 5;
                    if !projects.is_empty() {
                        let mut list = column()
                            .w_full()
                            .py(px(6.))
                            .border_t_1()
                            .border_color(look::hairline());
                        for (name, reaches) in projects.iter().take(SHOWN) {
                            list = list.child(link_repository_row(name.clone(), *reaches));
                        }
                        if projects.len() > SHOWN {
                            list =
                                list.child(
                                    div().h(px(30.)).px(px(14.)).flex().items_center().child(
                                        look::note(format!("{} more", projects.len() - SHOWN)),
                                    ),
                                );
                        }
                        rows.push(list.into_any_element());
                    }
                    look::card(rows)
                }
            };
        body = body.child(card);
        if self.github_operation.is_none()
            && let Some(error) = &self.error
        {
            body = body.child(look::error(error.clone()));
        }
        body
    }

    /// A GitHub sign-in is waiting on the browser, with nothing to choose
    /// or type here yet.
    pub fn github_waiting_in_browser(&self) -> bool {
        self.github_operation.as_ref().is_some_and(|op| {
            matches!(
                op["state"].as_str(),
                Some("created" | "authorizing" | "exchanging")
            )
        })
    }
    /// The GitHub connection's card holds the next action (choose an
    /// account, type the code, start again), so nothing else competes.
    pub fn github_needs_input(&self) -> bool {
        self.github_operation.as_ref().is_some_and(|op| {
            matches!(
                op["state"].as_str(),
                Some("choosing" | "confirming" | "expired" | "cancelled" | "failed")
            )
        })
    }
    /// The GitHub sign-in page this sign-in opened, to open it again.
    pub fn github_sign_in_url(&self) -> Option<String> {
        self.github_operation
            .as_ref()
            .and_then(|op| op["url"].as_str())
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned)
    }
    /// Stops waiting for the GitHub sign-in, as its Cancel does.
    pub fn cancel_github_sign_in(&mut self, cx: &mut Context<Self>) {
        if self.github_operation.is_some() {
            self.github_poll = None;
            self.github_action("github-cancel", "cancel", None, cx);
        }
    }
    /// The GitHub read is under way ("Check again").
    pub fn github_checking(&self) -> bool {
        self.pending.values().any(|p| p.kind == "github")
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

/// One of the workspace's repositories under the linked account: plain when
/// it reaches it, muted with a lock and "No access" when it doesn't.
fn link_repository_row(name: String, reaches: bool) -> Div {
    let tone = if reaches { look::text() } else { look::muted() };
    div()
        .w_full()
        .h(px(32.))
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div().flex_none().w(px(32.)).flex().justify_center().child(
                icon(if reaches {
                    "site-github"
                } else {
                    "status-permission"
                })
                .size(px(13.))
                .text_color(look::muted()),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .line_height(px(18.))
                .text_color(tone)
                .child(name),
        )
        .when(!reaches, |v| {
            v.child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .text_color(look::muted())
                    .child("No access"),
            )
        })
}
