//! Unknown GitHub identities must explicitly choose in the OAuth browser, not
//! merely in the app holding the initiating WorkOS bearer (login CSRF boundary).
use super::*;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserSelection {
    pub state: String,
    pub installation_id: i64,
}
pub struct BrowserTransaction {
    pub actor: String,
    pub owner: String,
    pub operation_id: String,
    /// The initiating app must enter the browser's code before anything links.
    pub confirmation: bool,
}
use zuse_browser_page::{Action, Card, Row as PageRow, Tone};
/// Whose GitHub account an installation lives on, in chooser order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum AccountKind {
    /// The signed-in GitHub user's own account.
    Own,
    Organization,
    /// Another user's personal account that shares repositories with the
    /// signed-in user. Selecting it grants only their writable subset.
    Shared,
}
/// One selectable installation on the chooser page.
#[derive(Debug, PartialEq, Eq)]
struct Choice {
    id: i64,
    login: String,
    avatar: Option<String>,
    kind: AccountKind,
    /// Already linked to this Zuse owner; selecting it again refreshes it.
    connected: bool,
}
impl Choice {
    /// `installation` is a `/user/installations` entry; `profile` is the
    /// signed-in GitHub user. Unusable entries yield `None`.
    fn parse(installation: &Value, profile: &Value, connected: &BTreeSet<i64>) -> Option<Self> {
        let id = installation["id"].as_i64().filter(|n| *n > 0)?;
        if !installation["suspended_at"].is_null() {
            return None;
        }
        let account = &installation["account"];
        let login = account["login"].as_str().filter(|s| valid_component(s))?;
        let kind = match account["type"].as_str() {
            Some("Organization") => AccountKind::Organization,
            Some("User") if account["id"].as_i64() != profile["id"].as_i64() => AccountKind::Shared,
            _ => AccountKind::Own,
        };
        Some(Self {
            id,
            login: login.to_owned(),
            // Validated and sized by the page renderer.
            avatar: account["avatar_url"].as_str().map(str::to_owned),
            kind,
            connected: connected.contains(&id),
        })
    }
    fn meta(&self) -> &'static str {
        match (self.kind, self.connected) {
            (AccountKind::Own, false) => "Personal account",
            (AccountKind::Own, true) => "Personal account · Connected",
            (AccountKind::Organization, false) => "Organization",
            (AccountKind::Organization, true) => "Organization · Connected",
            (AccountKind::Shared, false) => "Personal account · shared with you",
            (AccountKind::Shared, true) => "Personal account · shared with you · Connected",
        }
    }
}
/// Connected first, then the user's own account, organizations, and shared
/// accounts; GitHub's order is kept within each group.
fn sort_choices(choices: &mut [Choice]) {
    choices.sort_by_key(|choice| (!choice.connected, choice.kind));
}
/// What GitHub's install redirect reported, so the page follows on from it.
/// A hint only: choosing still takes the browser's own click.
#[derive(Clone, Copy, Debug, Default)]
pub struct SetupHint {
    /// The installation GitHub says was just created or updated.
    pub installed: Option<i64>,
    /// An organization owner was asked to approve the install.
    pub requested: bool,
    /// The Zuse app on this computer listens here for the confirmation
    /// code (from the browser's cookie, set when the app opened the link).
    pub return_port: Option<u16>,
    /// Back from handing the code to the app: wait for it to finish.
    pub handoff: bool,
}
/// The steps every GitHub connection page shows.
pub(super) const STEPS: &[&str] = &["Sign in", "Add account", "Done"];
impl NativeGithub {
    pub fn browser_origin_matches(&self, origin: &str) -> bool {
        origin == self.config.origin.origin().ascii_serialization()
    }
    pub(in crate::github::native) async fn browser_row(
        &self,
        state: &str,
        browser: Option<&str>,
    ) -> Result<sqlx::postgres::PgRow, ApiError> {
        let browser = browser
            .filter(|s| s.len() == 64)
            .ok_or_else(|| ApiError::forbidden("github_browser_mismatch"))?;
        if state.len() != 64 {
            return Err(ApiError::bad_request("invalid_github_state"));
        }
        let row=sqlx::query("SELECT o.operation_id,o.actor_id,o.owner_id,o.phase,o.sealed_pending FROM zuse_rust_github_operations o JOIN zuse_rust_github_users u ON u.actor_id=o.actor_id JOIN zuse_rust_github_scopes s ON s.owner_id=o.owner_id WHERE o.state_hash=$1 AND o.browser_hash=$2 AND o.expires_at>$3 AND ((o.actor_epoch=u.epoch AND o.scope_epoch=s.epoch AND u.state<>'revoking') OR o.phase='complete')")
            .bind(hash(state)).bind(hash(browser)).bind(now()).fetch_optional(&self.pool).await?.ok_or_else(||ApiError::forbidden("github_browser_mismatch"))?;
        let owner: String = row.try_get("owner_id")?;
        if !self.enabled(&owner) {
            return Err(ApiError::forbidden("github_native_disabled"));
        }
        Ok(row)
    }
    /// The initiating Zuse account, so a page opened from someone else's link
    /// can say whose account it would connect to.
    pub async fn browser_actor(
        &self,
        state: &str,
        browser: Option<&str>,
    ) -> Result<String, ApiError> {
        Ok(self
            .browser_row(state, browser)
            .await?
            .try_get("actor_id")?)
    }
    pub async fn browser_page(
        &self,
        state: &str,
        browser: Option<&str>,
        account: Option<&str>,
    ) -> Result<String, ApiError> {
        self.browser_page_after(state, browser, account, SetupHint::default())
            .await
    }
    /// The browser's next step, with one obvious action: install, use the
    /// account just installed on, choose among several, link a teammate's
    /// own GitHub, or wait for an organization owner's approval.
    pub async fn browser_page_after(
        &self,
        state: &str,
        browser: Option<&str>,
        account: Option<&str>,
        setup: SetupHint,
    ) -> Result<String, ApiError> {
        let row = self.browser_row(state, browser).await?;
        let id: String = row.try_get("operation_id")?;
        let phase: String = row.try_get("phase")?;
        if phase == "complete" {
            return Ok(zuse_browser_page::stepped_card(
                &Card::notice(
                    "GitHub",
                    "Connected",
                    Tone::Success,
                    "GitHub connected",
                    "Zuse is ready with your repositories. You can close this tab and go back to Zuse.",
                ),
                &zuse_browser_page::Steps {
                    labels: STEPS,
                    current: 2,
                    done: true,
                    guide: &[],
                },
                None,
            ));
        }
        if phase != "choosing" {
            return Err(ApiError::conflict("github_operation_unavailable"));
        }
        let pending: Pending = self.open(
            &format!("github-pending:{id}"),
            &row.try_get::<String, _>("sealed_pending")?,
        )?;
        let user = public_user(&pending.profile)?;
        let owner: String = row.try_get("owner_id")?;
        let workspace = match owner.strip_prefix("organization:") {
            Some(organization) => format!("Organization {organization}"),
            None => "Personal".into(),
        };
        let account = account
            .map(str::to_owned)
            .unwrap_or_else(|| "Unavailable".into());
        if let Some(confirmation) = &pending.confirmation {
            let confirmation = confirmation::Handoff {
                operation_id: &id,
                code: &confirmation.code,
                state,
                return_port: setup.return_port,
                waiting: setup.handoff,
            };
            return Ok(confirmation.page(&user.login, &account, &workspace));
        }
        let connected: BTreeSet<i64> = sqlx::query_scalar(
            "SELECT installation_id FROM zuse_rust_github_installations WHERE owner_id=$1 AND state='active'",
        )
        .bind(&owner)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect();
        let mut installations: Vec<Choice> = Vec::new();
        for page_number in 1..=100 {
            let response = self
                .get(
                    &format!("/user/installations?per_page=100&page={page_number}"),
                    &pending.credentials.access_token,
                )
                .await?;
            let entries = response["installations"]
                .as_array()
                .ok_or_else(unavailable)?;
            for installation in entries {
                let Some(choice) = Choice::parse(installation, &pending.profile, &connected) else {
                    continue;
                };
                if pending
                    .browser_installation
                    .is_some_and(|id| id != choice.id)
                {
                    continue;
                }
                installations.push(choice);
            }
            if entries.len() < 100 {
                break;
            }
            if page_number == 100 {
                return Err(ApiError::unavailable("github_pagination_limit"));
            }
        }
        sort_choices(&mut installations);
        // Just installed: that account alone, so the next click is obvious.
        let fresh = setup
            .installed
            .filter(|id| installations.iter().any(|choice| choice.id == *id));
        if let Some(id) = fresh {
            installations.retain(|choice| choice.id == id);
        }
        let ids: Vec<String> = installations
            .iter()
            .map(|choice| choice.id.to_string())
            .collect();
        let rows = installations
            .iter()
            .zip(&ids)
            .map(|(choice, id)| PageRow {
                name: &choice.login,
                meta: Some(choice.meta()),
                avatar: choice.avatar.as_deref(),
                action: Action::Form {
                    label: "Use",
                    action: "/v1/cloud/github/browser/select",
                    fields: vec![("state", state.to_owned()), ("installationId", id.clone())],
                    pending: "Connecting this installation… This may take a few seconds.",
                },
            })
            .collect();
        let install_url = self.install_url(state);
        let refresh = format!("/v1/cloud/github/browser?state={state}");
        let waiting = format!("{refresh}&requested=1");
        // A teammate in a workspace that is already connected links their
        // own GitHub; the workspace's installation is someone else's.
        let identity_only = (pending.browser_installation.is_none()
            || pending.browser_installation == Some(0))
            && !connected.is_empty();
        let fresh_title;
        let (title, description, guide, actions, refresh_after): (
            &str,
            &str,
            &[&str],
            Vec<Action>,
            Option<&str>,
        ) = if let Some(choice) = fresh.and(installations.first()) {
            fresh_title = format!("Use {}", choice.login);
            (
                fresh_title.as_str(),
                "Zuse is installed there. Use it for this workspace's repositories.",
                &["Click Use. Zuse finishes connecting on its own."],
                vec![Action::Link {
                    label: "Choose another account",
                    href: &refresh,
                    external: false,
                }],
                None,
            )
        } else if !installations.is_empty() {
            (
                "Choose a GitHub account",
                if pending.reused {
                    "Use another account or organization, or install Zuse on a new one."
                } else {
                    "Pick the account or organization whose repositories Zuse should use."
                },
                &[
                    "Click Use next to the account agents should work in.",
                    "Not listed? Install Zuse on it. GitHub brings you back here.",
                ],
                vec![Action::Link {
                    label: "Install on another account",
                    href: &install_url,
                    external: false,
                }],
                None,
            )
        } else if identity_only {
            (
                "Link your GitHub",
                "Zuse is already set up for this workspace. Link your account so cloud chats push and open pull requests as you.",
                &[],
                vec![Action::Form {
                    label: "Link my GitHub",
                    action: "/v1/cloud/github/browser/identity",
                    fields: vec![("state", state.to_owned())],
                    pending: "Linking your GitHub account…",
                }],
                None,
            )
        } else if setup.requested {
            (
                "Waiting for approval",
                "GitHub asked the organization's owners to approve Zuse.",
                &[
                    "An owner approves Zuse on GitHub. They don't need a Zuse account.",
                    "This page continues on its own once they do.",
                ],
                vec![Action::Link {
                    label: "Check again",
                    href: &waiting,
                    external: false,
                }],
                Some(waiting.as_str()),
            )
        } else {
            (
                "Install Zuse on GitHub",
                "Zuse isn't installed on any of your GitHub accounts yet.",
                &[
                    "On GitHub, pick your account or organization.",
                    "Choose all repositories, or only the ones agents should see.",
                    "Click Install. GitHub brings you back here.",
                ],
                vec![Action::Link {
                    label: "Install on GitHub",
                    href: &install_url,
                    external: false,
                }],
                None,
            )
        };
        let card = Card {
            integration: "GitHub",
            status: "",
            tone: Tone::Waiting,
            title,
            description,
            facts: vec![
                ("GitHub", user.login.clone()),
                ("Zuse", account),
                ("Workspace", workspace),
            ],
            rows,
            empty: None,
            actions,
            hint: Some(
                "Continue only if you started this from your own Zuse app and the Zuse account above is yours.",
            ),
        };
        Ok(zuse_browser_page::stepped_card(
            &card,
            &zuse_browser_page::Steps {
                labels: STEPS,
                current: 1,
                done: false,
                guide,
            },
            refresh_after.map(|href| (href, 10)),
        ))
    }
    pub fn browser_failure_page(&self, state: &str, code: &str) -> String {
        let (title, hint) = match code {
            "github_organization_approval_required" => (
                "Organization approval required",
                "Ask your GitHub organization owner to approve Members read access for the App. They do not need a Zuse account. Return here and check approval afterward.",
            ),
            "github_installation_admin_required" => (
                "Connect the workspace installation first",
                "Ask a Zuse organization administrator to link this GitHub installation. You can then connect your own GitHub identity to its repositories.",
            ),
            "github_organization_membership_required" | "github_repository_access_denied" => (
                "Repository access is required",
                "Your GitHub account needs active organization membership and writable access to the selected repositories.",
            ),
            _ => (
                "GitHub connection is not finished",
                "Your connection has been preserved for this session. Check the installation and try again, or cancel and start a new connection in Zuse.",
            ),
        };
        let retry = format!("/v1/cloud/github/browser?state={state}");
        zuse_browser_page::card(&Card {
            actions: vec![Action::Link {
                label: "Try again",
                href: &retry,
                external: false,
            }],
            ..Card::notice("GitHub", "Not finished", Tone::Failure, title, hint)
        })
    }
    /// The browser's cookie is mandatory even when the app knows its own state
    /// and bearer. Once chosen, another installation cannot replace this consent.
    pub async fn confirm_browser(
        &self,
        selection: &BrowserSelection,
        browser: Option<&str>,
    ) -> Result<BrowserTransaction, ApiError> {
        if selection.installation_id <= 0 {
            return Err(ApiError::bad_request("invalid_github_installation"));
        }
        let row = self.browser_row(&selection.state, browser).await?;
        let id: String = row.try_get("operation_id")?;
        let phase: String = row.try_get("phase")?;
        if phase != "choosing" {
            return Err(ApiError::conflict("github_operation_unavailable"));
        }
        let sealed: String = row.try_get("sealed_pending")?;
        let mut pending: Pending = self.open(&format!("github-pending:{id}"), &sealed)?;
        if pending
            .browser_installation
            .is_some_and(|id| id != selection.installation_id)
        {
            return Err(ApiError::conflict("github_browser_choice_changed"));
        }
        pending.browser_installation = Some(selection.installation_id);
        let confirmation = self.require_confirmation(&mut pending);
        let next = self.seal(&format!("github-pending:{id}"), &pending)?;
        let updated=sqlx::query("UPDATE zuse_rust_github_operations SET sealed_pending=$3 WHERE operation_id=$1 AND phase='choosing' AND sealed_pending=$2 AND expires_at>$4")
            .bind(&id).bind(sealed).bind(next).bind(now()).execute(&self.pool).await?;
        if updated.rows_affected() != 1 {
            return Err(ApiError::conflict("github_operation_unavailable"));
        }
        let transaction = BrowserTransaction {
            actor: row.try_get("actor_id")?,
            owner: row.try_get("owner_id")?,
            operation_id: id,
            confirmation,
        };
        if confirmation {
            self.announce_confirmation(&transaction).await;
        }
        Ok(transaction)
    }
}
