//! Reference Cloud → Usage and billing, backed by the host account authority.
use crate::{settings::widgets, state::AppState, theme::Theme};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use zuse_model::cloud_billing::{cap_dollars, cap_micros};
use zuse_protocol::cloud_billing::{BillingSummary, BillingUsageItem, BillingUsagePage};
use zuse_rpc::methods;
type Owner = (String, Option<String>);
mod member_limits_ui;
mod phones_ui;
fn active_owner(state: &AppState) -> Option<Owner> {
    Some((
        state.cloud_user_id()?.to_owned(),
        state.cloud_organization_id().map(str::to_owned),
    ))
}

fn request_params(owner: &Owner, mut params: Value) -> Value {
    params["expectedAccountId"] = json!(owner.0);
    params["expectedOrganizationId"] = json!(owner.1);
    params
}
fn bound(value: &Value, owner: &Owner) -> bool {
    value["accountId"].as_str() == Some(owner.0.as_str())
        && value["organizationId"].as_str() == owner.1.as_deref()
}
/// Which Cloud settings page this entity renders. One entity backs every
/// Cloud page so account state and in-flight requests survive navigation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloudView {
    #[default]
    Overview,
    Repositories,
    Environments,
    Machine,
    Agents,
    /// Settings → Usage: machine minutes by computer and by chat.
    Compute,
    Billing,
}
impl CloudView {
    fn panel_page(self) -> Option<zuse_viewport::cloud_repositories::CloudPage> {
        use zuse_viewport::cloud_repositories::CloudPage;
        Some(match self {
            CloudView::Overview => CloudPage::Overview,
            CloudView::Repositories => CloudPage::Repositories,
            CloudView::Environments => CloudPage::Environments,
            CloudView::Machine => CloudPage::Machine,
            CloudView::Agents => CloudPage::Agents,
            CloudView::Compute | CloudView::Billing => return None,
        })
    }
    fn from_page(page: zuse_viewport::cloud_repositories::CloudPage) -> Self {
        use zuse_viewport::cloud_repositories::CloudPage;
        match page {
            CloudPage::All | CloudPage::Overview => CloudView::Overview,
            CloudPage::Repositories => CloudView::Repositories,
            CloudPage::Environments => CloudView::Environments,
            CloudPage::Machine => CloudView::Machine,
            CloudPage::Agents => CloudView::Agents,
        }
    }
    fn heading(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            CloudView::Overview => (
                "Cloud computer",
                "Agents run on fresh cloud computers that keep working after you close Zuse.",
            ),
            CloudView::Repositories => (
                "Repositories",
                "Connect GitHub and choose which repositories cloud computers can check out.",
            ),
            CloudView::Environments => (
                "Environments",
                "Setup commands, services and secrets for each repository, applied when a task's computer starts.",
            ),
            CloudView::Machine => (
                "Machine",
                "One machine image for all your repositories: the tools, packages and instructions every task starts with.",
            ),
            CloudView::Agents => (
                "Agent accounts",
                "The subscriptions and keys cloud chats run on: yours first, then the workspace's, then Zuse credits.",
            ),
            CloudView::Compute => return None,
            CloudView::Billing => (
                "Billing",
                "Your Cloud plan, the machine minutes left this cycle, and invoices.",
            ),
        })
    }
}
/// Asks Settings to show another page (overview rows, billing links).
#[derive(Clone, Debug)]
pub enum Navigate {
    Cloud(CloudView),
    /// "Configure with an agent": a setup chat on this repository whose
    /// agent configures the account's machine image.
    StartSetupChat(zuse_viewport::cloud_repositories::StartSetupChat),
    /// Launch or re-run the guided Cloud onboarding flow.
    StartOnboarding(Option<&'static str>),
}
/// The most usage pages fetched for one period (100 entries each).
const USAGE_PAGES: usize = 10;
pub struct CloudBillingPage {
    view: CloudView,
    usage_pages: usize,
    repository_panel: Entity<zuse_viewport::cloud_repositories::RepositoryPanel>,
    slack_panel: Entity<zuse_viewport::slack_settings::SlackPanel>,
    /// The app's model picker, lent to the Slack panel's agent row.
    _slack_agent_picker: Entity<crate::pickers::Pickers>,
    slack_tasks: std::collections::HashMap<u64, Task<()>>,
    repository_tasks: std::collections::HashMap<u64, Task<()>>,
    state: Entity<AppState>,
    owner: Option<Owner>,
    loaded: bool,
    account_task: Option<Task<()>>,
    account_error: Option<String>,
    task: Option<Task<()>>,
    portal_task: Option<Task<()>>,
    subscription_task: Option<Task<()>>,
    subscribed: Option<bool>,
    catalog: Option<zuse_protocol::cloud_billing::plans::PlanCatalog>,
    credits: Option<zuse_protocol::cloud_billing::PrepaidBalance>,
    credit_task: Option<Task<()>>,
    credit_amount: i64,
    credit_error: Option<String>,
    summary: Option<BillingSummary>,
    items: Vec<BillingUsageItem>,
    cursor: Option<String>,
    error: Option<String>,
    notice: Option<String>,
    cap: Entity<zuse_viewport::input::TextInput>,
    credit_focus: [FocusHandle; 4],
    workspaces: Vec<Value>,
    history_open: bool,
    workspace_task: Option<Task<()>>,
    cap_request: Option<(i64, String)>,
    credit_request: Option<(i64, String)>,
    checkout_request: Option<(&'static str, String)>,
    /// The account feed subscription for `events_owner`. Billing and machine
    /// image views refetch on its hints instead of polling.
    events: Option<Task<()>>,
    events_owner: Option<Owner>,
    /// A billing hint arrived while a billing read was in flight.
    reload_from_feed: bool,
    /// Per-member limits; `None` until read, or for members without billing access.
    limits: Option<zuse_protocol::cloud_billing::MemberLimits>,
    limits_task: Option<Task<()>>,
    /// The workspace default and the selected member's limit.
    limit_inputs: [Entity<zuse_viewport::input::TextInput>; 2],
    limit_member: Option<String>,
    budgets: Entity<zuse_viewport::budgets::card::BudgetCard>,
    /// Member row whose ⋯ menu is open.
    limit_menu: Option<usize>,
    scope: zuse_viewport::cloud_billing_view::Scope,
    split: zuse_viewport::cloud_billing_view::Split,
    /// Active workspace name and visible members, supplied by the shell.
    workspace_name: Option<String>,
    members: Vec<(String, String)>,
    billing_restricted: bool,
    /// Cloud phone settings; `None` until read, or when the service has none.
    phones: Option<zuse_protocol::cloud_phones::PhoneSettings>,
    phone_task: Option<Task<()>>,
    phone_call: Option<phones_ui::PhoneCall>,
    phone_error: Option<String>,
    /// The Revyl API key being connected; cleared once connected.
    phone_key: Entity<zuse_viewport::input::TextInput>,
}
impl EventEmitter<Navigate> for CloudBillingPage {}
/// What one account feed frame asks the Cloud settings pages to do.
#[derive(Debug, Default, PartialEq, Eq)]
struct FeedEffect {
    live: Option<bool>,
    billing: bool,
    /// Non-billing hints for the repository/machine panel.
    hints: Vec<(String, String)>,
}
fn feed_effect(data: &Value) -> FeedEffect {
    let mut effect = FeedEffect::default();
    match data["type"].as_str() {
        Some("connected") => {
            effect.live = Some(true);
            effect.billing = true;
        }
        Some("revalidate") if data["live"] == true => effect.live = Some(true),
        Some("reset") => effect.billing = true,
        Some("events") => {
            for event in data["events"].as_array().into_iter().flatten() {
                let (Some(kind), Some(resource)) =
                    (event["kind"].as_str(), event["resourceId"].as_str())
                else {
                    continue;
                };
                if kind == "billing" {
                    effect.billing = true;
                } else if !effect.hints.iter().any(|(k, r)| k == kind && r == resource) {
                    effect.hints.push((kind.into(), resource.into()));
                }
            }
        }
        Some("reconnecting" | "disabled" | "closed" | "error") => effect.live = Some(false),
        _ => {}
    }
    effect
}
impl CloudBillingPage {
    pub fn set_view(&mut self, view: CloudView, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.view = view;
        if let Some(page) = view.panel_page() {
            self.repository_panel
                .update(cx, |panel, cx| panel.set_page(page, cx));
        }
        if matches!(view, CloudView::Compute | CloudView::Billing) && self.owner.is_some() {
            self.load(false, cx);
        }
        cx.notify();
    }
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        zuse_viewport::input::bind_keys(cx);
        let slack_panel = cx.new(|cx| zuse_viewport::slack_settings::SlackPanel::new(window, cx));
        cx.observe(&slack_panel, |_, _, cx| cx.notify()).detach();
        let slack_agent_picker = slack_agent_picker(&state, &slack_panel, cx);
        cx.subscribe(
            &slack_panel,
            |this, panel, event: &zuse_viewport::cloud_repositories::Request, cx| match event {
                zuse_viewport::cloud_repositories::Request::Cancel { id } => {
                    this.slack_tasks.remove(id);
                }
                zuse_viewport::cloud_repositories::Request::Call { id, method, params } => {
                    let Some(engine) = crate::computers::local_engine(cx) else {
                        panel.update(cx, |p, cx| {
                            p.receive(*id, Err("Account connection unavailable.".into()), cx)
                        });
                        return;
                    };
                    let id = *id;
                    let method = *method;
                    let params = params.clone();
                    let panel = panel.clone();
                    let job = gpui_tokio::Tokio::spawn(cx, async move {
                        engine
                            .client()
                            .call_scoped(method, params)
                            .await
                            .map_err(|e| e.to_string())
                    });
                    let task = cx.spawn(async move |this, cx| {
                        let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
                        let _ = this.update(cx, |this, cx| {
                            this.slack_tasks.remove(&id);
                            panel.update(cx, |p, cx| p.receive(id, result, cx));
                        });
                    });
                    this.slack_tasks.insert(id, task);
                }
            },
        )
        .detach();
        let repository_panel =
            cx.new(|cx| zuse_viewport::cloud_repositories::RepositoryPanel::new(window, cx));
        cx.observe(&repository_panel, |_, _, cx| cx.notify())
            .detach();
        repository_panel.update(cx, |panel, cx| {
            panel.set_page(zuse_viewport::cloud_repositories::CloudPage::Overview, cx)
        });
        cx.subscribe(
            &repository_panel,
            |_, _, event: &zuse_viewport::cloud_repositories::OpenPage, cx| {
                cx.emit(Navigate::Cloud(CloudView::from_page(event.0)));
            },
        )
        .detach();
        cx.subscribe(
            &repository_panel,
            |_, _, event: &zuse_viewport::cloud_repositories::StartSetupChat, cx| {
                cx.emit(Navigate::StartSetupChat(event.clone()));
            },
        )
        .detach();
        cx.subscribe(
            &repository_panel,
            |this, panel, event: &zuse_viewport::cloud_repositories::Request, cx| {
                use zuse_viewport::cloud_repositories::Request;
                match event {
                    Request::Cancel { id } => {
                        this.repository_tasks.remove(id);
                    }
                    Request::Call { id, method, params } => {
                        let Some(engine) = crate::computers::local_engine(cx) else {
                            panel.update(cx, |panel, cx| {
                                panel.receive(
                                    *id,
                                    Err("The account connection is unavailable.".into()),
                                    cx,
                                )
                            });
                            return;
                        };
                        let id = *id;
                        let method = *method;
                        let params = params.clone();
                        let panel = panel.clone();
                        let job = gpui_tokio::Tokio::spawn(cx, async move {
                            engine
                                .client()
                                .call_scoped(method, params)
                                .await
                                .map_err(|e| e.to_string())
                        });
                        let task = cx.spawn(async move |this, cx| {
                            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
                            let _ = this.update(cx, |this, cx| {
                                this.repository_tasks.remove(&id);
                                panel.update(cx, |panel, cx| panel.receive(id, result, cx));
                            });
                        });
                        this.repository_tasks.insert(id, task);
                    }
                }
            },
        )
        .detach();
        let cap = cx.new(|cx| {
            zuse_viewport::input::TextInput::new("Monthly overage cap in dollars", window, cx)
        });
        let phone_key =
            cx.new(|cx| zuse_viewport::input::TextInput::password("Revyl API key", window, cx));
        cx.observe(&phone_key, |_, _, cx| cx.notify()).detach();
        cx.subscribe(
            &phone_key,
            |this, _, _: &zuse_viewport::input::Submitted, cx| {
                this.load_phones(phones_ui::PhoneCall::Connect, cx)
            },
        )
        .detach();
        cx.observe(&state, |_: &mut Self, _, cx| cx.notify())
            .detach();
        // The browser's `zuse://github/confirm` link; the panel ignores any
        // operation it did not start.
        cx.subscribe(
            &state,
            |this, _, link: &crate::links::GithubConfirmLink, cx| {
                this.repository_panel.update(cx, |panel, cx| {
                    panel.confirm_github_from_link(&link.operation_id, &link.code, cx);
                });
            },
        )
        .detach();
        let budgets = super::budget::card(&state, window, cx);
        Self {
            view: CloudView::Overview,
            usage_pages: 0,
            slack_panel,
            _slack_agent_picker: slack_agent_picker,
            slack_tasks: Default::default(),
            repository_panel,
            repository_tasks: Default::default(),
            state,
            owner: None,
            loaded: false,
            account_task: None,
            account_error: None,
            task: None,
            portal_task: None,
            subscription_task: None,
            subscribed: None,
            catalog: None,
            credits: None,
            credit_task: None,
            credit_amount: 2500,
            credit_error: None,
            summary: None,
            items: vec![],
            cursor: None,
            error: None,
            notice: None,
            cap,
            credit_focus: std::array::from_fn(|_| cx.focus_handle()),
            workspaces: vec![],
            history_open: false,
            workspace_task: None,
            cap_request: None,
            credit_request: None,
            checkout_request: None,
            events: None,
            events_owner: None,
            reload_from_feed: false,
            limits: None,
            limits_task: None,
            limit_inputs: ["No limit", "No limit"]
                .map(|label| cx.new(|cx| zuse_viewport::input::TextInput::new(label, window, cx))),
            limit_member: None,
            budgets,
            limit_menu: None,
            scope: Default::default(),
            split: Default::default(),
            workspace_name: None,
            members: vec![],
            billing_restricted: false,
            phones: None,
            phone_task: None,
            phone_call: None,
            phone_error: None,
            phone_key,
        }
    }
    /// Follows the account feed while this page exists. Hints carry only kinds
    /// and IDs; every refetch goes through the authorized reads above.
    fn watch_events(&mut self, cx: &mut Context<Self>) {
        self.events_owner = self.owner.clone();
        self.events = None;
        self.repository_panel
            .update(cx, |panel, cx| panel.set_account_feed_live(false, cx));
        let Some(owner) = self.owner.clone() else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            self.events_owner = None;
            return;
        };
        self.events = Some(cx.spawn(async move |this, cx| {
            let params = request_params(&owner, json!({}));
            if let Ok(mut stream) = engine
                .client()
                .subscribe_scoped(methods::CLOUD_EVENTS, params)
                .await
            {
                while let Some(value) = stream.recv().await {
                    if !bound(&value, &owner) {
                        continue;
                    }
                    let effect = feed_effect(&value["data"]);
                    if this
                        .update(cx, |this, cx| this.apply_feed(effect, cx))
                        .is_err()
                    {
                        return;
                    }
                }
            }
            // Polls resume until a new subscription connects.
            let _ = this.update(cx, |this, cx| {
                this.repository_panel
                    .update(cx, |panel, cx| panel.set_account_feed_live(false, cx));
            });
            cx.background_executor()
                .timer(std::time::Duration::from_secs(5))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.events_owner = None;
                cx.notify();
            });
        }));
    }
    fn apply_feed(&mut self, effect: FeedEffect, cx: &mut Context<Self>) {
        if let Some(live) = effect.live {
            self.repository_panel
                .update(cx, |panel, cx| panel.set_account_feed_live(live, cx));
        }
        for (kind, resource) in &effect.hints {
            self.repository_panel
                .update(cx, |panel, cx| panel.account_event(kind, resource, cx));
        }
        if effect.billing
            && self.loaded
            && matches!(self.view, CloudView::Compute | CloudView::Billing)
        {
            if self.task.is_some() {
                self.reload_from_feed = true;
            } else {
                self.load(false, cx);
            }
        }
    }
    /// The shell passes the active workspace's name and visible members so
    /// Billing can name the workspace and Usage can name who spent what.
    pub fn set_identity(
        &mut self,
        workspace_name: Option<String>,
        members: Vec<(String, String)>,
        billing_restricted: bool,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_name != workspace_name
            || self.members != members
            || self.billing_restricted != billing_restricted
        {
            self.workspace_name = workspace_name;
            self.members = members;
            self.billing_restricted = billing_restricted;
            cx.notify();
        }
    }
    fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.account_task.is_some() {
            return;
        }
        if let Some(url) = self
            .state
            .read(cx)
            .cloud_account()
            .and_then(|status| status["login"]["url"].as_str().map(str::to_owned))
            .filter(|url| url.starts_with("https://"))
        {
            cx.open_url(&url);
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        self.account_error = None;
        self.account_task = Some(cx.spawn(async move |this, cx| {
            let result = engine.start_account_sign_in().await;
            let _ = this.update(cx, |this, cx| {
                this.account_task = None;
                match result {
                    Ok(Some(url)) => cx.open_url(&url),
                    Ok(None) => {}
                    Err(error) => this.account_error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn load(&mut self, more: bool, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        if !more {
            self.load_workspaces(cx);
            self.load_subscriptions(cx);
            self.load_credits(false, cx);
            self.load_limits(None, cx);
            self.load_phones(phones_ui::PhoneCall::Read, cx);
        }
        self.loaded = true;
        self.error = None;
        self.usage_pages = if more { self.usage_pages + 1 } else { 1 };
        let cursor = if more { self.cursor.clone() } else { None };
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            futures::try_join!(
                engine.client().call_scoped(
                    methods::CLOUD_BILLING_SUMMARY,
                    request_params(&expected, json!({}))
                ),
                engine.client().call_scoped(
                    methods::CLOUD_BILLING_USAGE,
                    request_params(&expected, json!({"limit":100,"cursor":cursor}))
                )
            )
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.task = None;
                if std::mem::take(&mut this.reload_from_feed) {
                    this.load(false, cx);
                    return;
                }
                match result {
                    Ok(Ok((summary, page))) if bound(&summary, &owner) && bound(&page, &owner) => {
                        let data =
                            serde_json::from_value::<BillingSummary>(summary["data"].clone())
                                .and_then(|summary| {
                                    serde_json::from_value::<BillingUsagePage>(page["data"].clone())
                                        .map(|page| (summary, page))
                                });
                        match data {
                            Ok((summary, page)) => {
                                if !more {
                                    this.items.clear();
                                    this.cap.update(cx, |input, cx| {
                                        input.set_value(cap_dollars(summary.overage_cap_micros), cx)
                                    });
                                }
                                for item in page.items {
                                    if !this.items.iter().any(|old| old.entry_id == item.entry_id) {
                                        this.items.push(item);
                                    }
                                }
                                this.cursor = page.next_cursor;
                                this.summary = Some(summary);
                                // The usage map needs the whole period, not a page.
                                if this.cursor.is_some() && this.usage_pages < USAGE_PAGES {
                                    this.load(true, cx);
                                }
                            }
                            Err(_) => {
                                this.error = Some(
                                    "Cloud billing returned an invalid response. Refresh to retry."
                                        .into(),
                                )
                            }
                        }
                    }
                    Ok(Err(error)) => {
                        let message = error.to_string();
                        if this.subscribed != Some(false)
                            || message != "An active cloud billing period is required."
                        {
                            this.error = Some(message);
                        }
                    }
                    _ => {
                        this.error = Some("Could not load cloud billing. Refresh to retry.".into())
                    }
                }
                cx.notify();
            });
        }));
    }
    fn load_workspaces(&mut self, cx: &mut Context<Self>) {
        if self.workspace_task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)).filter(|(_, org)| org.is_none()) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let expected = owner.clone();
        self.workspace_task = Some(cx.spawn(async move |this, cx| {
            let value = engine
                .client()
                .call_scoped(
                    methods::CLOUD_WORKSPACES,
                    request_params(&expected, json!({})),
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.workspace_task = None;
                match value {
                    Ok(value) if bound(&value, &owner) => {
                        this.workspaces =
                            value["workspaces"].as_array().cloned().unwrap_or_default()
                    }
                    Err(error) => this.error = Some(error.to_string()),
                    _ => {
                        this.error =
                            Some("Could not load cloud workspaces. Refresh to retry.".into())
                    }
                }
                cx.notify();
            });
        }));
    }
    fn load_subscriptions(&mut self, cx: &mut Context<Self>) {
        if self.subscription_task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    methods::CLOUD_BILLING_ENTITLEMENTS,
                    request_params(&expected, json!({})),
                )
                .await
        });
        self.subscription_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.subscription_task = None;
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        this.subscribed = zuse_model::cloud_billing::cloud_subscribed(
                            &value["data"],
                            chrono::Utc::now().timestamp_millis(),
                        );
                        this.catalog =
                            serde_json::from_value(value["data"]["catalog"].clone()).ok();
                        if this.subscribed == Some(false)
                            && this.error.as_deref()
                                == Some("An active cloud billing period is required.")
                        {
                            this.error = None;
                        }
                        if this.subscribed.is_none() {
                            this.error =
                                Some("Could not read the subscription. Refresh to retry.".into());
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    _ => {
                        this.error =
                            Some("Could not load the subscription. Refresh to retry.".into())
                    }
                }
                cx.notify();
            });
        }));
    }
    /// Opens the billing portal (`offer: None`) or checks out a plan offer.
    /// While subscribed, checkout answers with the portal link that switches
    /// plans, or converts a trial to Cloud with nothing to open.
    pub(crate) fn billing_link(&mut self, offer: Option<&'static str>, cx: &mut Context<Self>) {
        if self.portal_task.is_some() {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let subscribed = offer.is_none();
        self.error = None;
        let checkout_key = offer.map(|offer| match &self.checkout_request {
            Some((pending, key)) if *pending == offer => key.clone(),
            _ => {
                let key = uuid::Uuid::new_v4().to_string();
                self.checkout_request = Some((offer, key.clone()));
                key
            }
        });
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    if subscribed {
                        methods::CLOUD_BILLING_PORTAL
                    } else {
                        methods::CLOUD_BILLING_CHECKOUT
                    },
                    request_params(
                        &expected,
                        if subscribed {
                            json!({})
                        } else {
                            json!({"offerId":offer,"idempotencyKey":checkout_key})
                        },
                    ),
                )
                .await
        });
        self.portal_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.portal_task = None;
                match result {
                    Ok(Ok(value))
                        if bound(&value, &owner) && value["data"]["trialConverted"] == true =>
                    {
                        this.checkout_request = None;
                        this.notice = Some("Cloud started. Your trial has ended.".into());
                        this.load(false, cx);
                    }
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        if let Some(url) = value["data"][if subscribed {
                            "portalUrl"
                        } else {
                            "checkoutUrl"
                        }]
                        .as_str()
                        .filter(|url| url.starts_with("https://"))
                        {
                            if !subscribed {
                                this.checkout_request = None;
                            }
                            cx.open_url(url);
                        } else {
                            this.error = Some(
                                "The billing provider returned an invalid portal link.".into(),
                            );
                        }
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    _ => this.error = Some("Could not open billing. Try again.".into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn load_credits(&mut self, buy: bool, cx: &mut Context<Self>) {
        if self.credit_task.is_some() {
            return;
        }
        if buy && !self.credits.as_ref().is_some_and(|v| v.available) {
            return;
        }
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let amount = self.credit_amount;
        if buy && self.credit_request.as_ref().is_none_or(|r| r.0 != amount) {
            self.credit_request = Some((amount, uuid::Uuid::new_v4().to_string()));
        }
        let credit_key = self.credit_request.as_ref().map(|r| r.1.clone());
        self.credit_error = None;
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    if buy {
                        methods::CLOUD_PREPAID_CHECKOUT
                    } else {
                        methods::CLOUD_PREPAID_BALANCE
                    },
                    request_params(
                        &expected,
                        if buy {
                            json!({"amountCents":amount,"idempotencyKey":credit_key})
                        } else {
                            json!({})
                        },
                    ),
                )
                .await
        });
        self.credit_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.credit_task = None;
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        if buy {
                            if let Some(url) = value["data"]["checkoutUrl"]
                                .as_str()
                                .filter(|s| s.starts_with("https://"))
                            {
                                this.credit_request = None;
                                cx.open_url(url);
                            } else {
                                this.credit_error = Some(
                                    "The provider returned an invalid credit checkout link.".into(),
                                );
                            }
                        } else {
                            match serde_json::from_value(value["data"].clone()) {
                                Ok(balance) => this.credits = Some(balance),
                                Err(_) => {
                                    this.credit_error = Some(
                                        "Could not read the prepaid balance. Refresh to retry."
                                            .into(),
                                    )
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => this.credit_error = Some(e.to_string()),
                    _ => {
                        this.credit_error =
                            Some("Could not load prepaid credits. Refresh to retry.".into())
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn save(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(amount) = cap_micros(&self.cap.read(cx).value(cx)) else {
            self.error =
                Some("Enter a nonnegative dollar amount with up to six decimal places.".into());
            cx.notify();
            return;
        };
        let Some(owner) = active_owner(self.state.read(cx)) else {
            return;
        };
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        if !self
            .cap_request
            .as_ref()
            .is_some_and(|(value, _)| *value == amount)
        {
            self.cap_request = Some((amount, uuid::Uuid::new_v4().to_string()));
        }
        let key = self.cap_request.as_ref().unwrap().1.clone();
        self.error = None;
        self.notice = None;
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    methods::CLOUD_BILLING_CAP,
                    request_params(
                        &expected,
                        json!({"overageCapMicros":amount,"idempotencyKey":key}),
                    ),
                )
                .await
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner) {
                    return;
                }
                this.task = None;
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        match serde_json::from_value::<BillingSummary>(value["data"].clone()) {
                            Ok(summary) => {
                                this.cap.update(cx, |input, cx| {
                                    input.set_value(cap_dollars(summary.overage_cap_micros), cx)
                                });
                                this.summary = Some(summary);
                                this.cap_request = None;
                                this.notice = Some("Monthly overage cap saved.".into());
                            }
                            Err(_) => this.error = Some(
                                "Could not verify the saved cap. Refresh before changing it again."
                                    .into(),
                            ),
                        }
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    _ => {
                        this.error = Some(
                            "The cap request was interrupted. Retry to check the same request."
                                .into(),
                        )
                    }
                }
                cx.notify();
            });
        }));
    }
}
impl Render for CloudBillingPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active = active_owner(self.state.read(cx));
        if self.owner != active {
            self.owner = active;
            self.loaded = false;
            self.task = None;
            self.portal_task = None;
            self.subscription_task = None;
            self.subscribed = None;
            self.catalog = None;
            self.credits = None;
            self.credit_task = None;
            self.credit_amount = 2500;
            self.credit_error = None;
            self.summary = None;
            self.workspaces.clear();
            self.history_open = false;
            self.workspace_task = None;
            self.items.clear();
            self.cursor = None;
            self.error = None;
            self.notice = None;
            self.cap_request = None;
            self.credit_request = None;
            self.checkout_request = None;
            self.limits = None;
            self.limits_task = None;
            self.limit_member = None;
            for input in &self.limit_inputs {
                input.update(cx, |i, cx| i.set_value(String::new(), cx));
            }
            self.cap.update(cx, |i, cx| i.set_value("".into(), cx));
            self.phones = None;
            self.phone_task = None;
            self.phone_call = None;
            self.phone_error = None;
            self.phone_key
                .update(cx, |i, cx| i.set_value(String::new(), cx));
        }
        if !self.loaded {
            self.load(false, cx);
        }
        self.repository_panel
            .update(cx, |panel, cx| panel.bind_owner(self.owner.clone(), cx));
        if self.events_owner != self.owner {
            self.watch_events(cx);
        }
        self.slack_panel
            .update(cx, |panel, cx| panel.bind_owner(self.owner.clone(), cx));
        let theme = Theme::of(cx).for_settings_surface();
        zuse_viewport::palette::set_light(theme.appearance.is_light());
        let busy = self.task.is_some();
        let billing_description = format!(
            "Plan, balance and invoices for {}",
            self.workspace_name.as_deref().unwrap_or("this workspace")
        );
        let billing = self.view == CloudView::Billing;
        let mut body = widgets::settings_page_column(window)
            .when(self.view == CloudView::Compute, |body| body.pt_0())
            .when_some(self.view.heading(), |body, (title, description)| {
                let description = if billing {
                    billing_description.as_str()
                } else {
                    description
                };
                body.child(widgets::section_title(&theme, title, description))
            });
        if self.owner.is_none() {
            if self.state.read(cx).cloud_account().is_some() {
                let pending = self.account_task.is_some();
                let login = self
                    .state
                    .read(cx)
                    .cloud_account()
                    .is_some_and(|value| value["login"].is_object());
                let status = self.state.read(cx).cloud_account();
                let error = self
                    .account_error
                    .as_deref()
                    .or_else(|| status.as_ref().and_then(|value| value["error"].as_str()));
                body = body.child(
                    zuse_viewport::cloud_settings::account_gate(
                        zuse_viewport::cloud_settings::sign_in_button(
                            "cloud-account-sign-in",
                            if pending {
                                "Signing in…"
                            } else if login {
                                "Continue sign-in"
                            } else {
                                "Sign in"
                            },
                        )
                        .when(pending, |view| view.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                        error,
                        cx,
                    )
                    .mt(px(20.)),
                );
            } else {
                // Never leave the page blank while the account is unknown.
                body = body.child(
                    widgets::section_stack().child(
                        widgets::group(&theme, "Connecting to Cloud", "").child(
                            widgets::section_card(&theme).mt_0().child(
                                widgets::card_row(&theme, true).child(widgets::row_copy(
                                    &theme,
                                    "Checking your account…",
                                    "Setup appears here as soon as Zuse reaches Cloud. If it stays empty, check your connection, then sign in from General.",
                                )),
                            ),
                        ),
                    ),
                );
            }
            return body.into_any_element();
        }
        if self.billing_restricted && matches!(self.view, CloudView::Billing | CloudView::Compute) {
            use zuse_viewport::cloud_settings::kit;
            return body
                .child(kit::section(
                    if billing {
                        "Workspace billing"
                    } else {
                        "Cloud compute"
                    },
                    "Owners, admins and billing members have access.",
                    None,
                    kit::empty_state("lock", "Restricted by your workspace role", "", None),
                ))
                .into_any_element();
        }
        use zuse_viewport::cloud_billing_view as view;
        let data = view::Data {
            subscribed: self.subscribed,
            pending: view::Pending {
                loading: busy || self.subscription_task.is_some(),
                subscription: self.portal_task.is_some(),
                credits: self.credit_task.is_some(),
                cap: busy && self.cap_request.is_some(),
                limits: self.limits_task.is_some(),
            },
            summary: self.summary.as_ref(),
            catalog: self.catalog.as_ref(),
            usage: &self.items,
            credits: self.credits.as_ref(),
            credit_amount: self.credit_amount,
            error: self.error.as_deref(),
            credit_error: self.credit_error.as_deref(),
            more: self.cursor.is_some(),
            history_open: self.history_open,
            workspaces: &self.workspaces,
            personal: self.owner.as_ref().is_some_and(|(_, org)| org.is_none()),
            workspace_name: self.workspace_name.as_deref(),
            viewer: self.owner.as_ref().map(|(account, _)| account.as_str()),
            members: &self.members,
            scope: self.scope,
            split: self.split,
            limits: self
                .limits
                .as_ref()
                .filter(|_| self.owner.as_ref().is_some_and(|(_, org)| org.is_some())),
            limit_member: self.limit_member.as_deref(),
            limit_menu: self.limit_menu,
            limits_dirty: self.limits.as_ref().is_some_and(|limits| {
                view::default_dirty(limits, &self.limit_inputs[0].read(cx).value(cx))
            }),
            // Limits are only readable with billing access, which also
            // allows changing them.
            manage_limits: true,
            // This computer's own budget is on General.
            budgets: self
                .budgets
                .read(cx)
                .editable()
                .is_some_and(|status| !status.local)
                .then(|| self.budgets.clone()),
        };
        let action = |this: &mut Self, action, _window: &mut Window, cx: &mut Context<Self>| {
            match action {
                view::Action::Refresh => this.load(false, cx),
                view::Action::RefreshCredits => this.load_credits(false, cx),
                view::Action::Checkout(offer) => this.billing_link(Some(offer), cx),
                view::Action::ManageSubscription => this.billing_link(None, cx),
                view::Action::RaiseCap => {
                    if this.view != CloudView::Billing {
                        cx.emit(Navigate::Cloud(CloudView::Billing));
                    }
                    this.cap.update(cx, |input, cx| input.focus(cx));
                }
                view::Action::SaveCap => this.save(cx),
                view::Action::SelectCredit(amount) => this.credit_amount = amount,
                view::Action::BuyCredits => this.load_credits(true, cx),
                view::Action::MoreUsage => this.load(true, cx),
                view::Action::ToggleUsageHistory => this.history_open = !this.history_open,
                view::Action::OpenBilling => cx.emit(Navigate::Cloud(CloudView::Billing)),
                view::Action::OpenUsage => cx.emit(Navigate::Cloud(CloudView::Compute)),
                view::Action::OpenAgents => cx.emit(Navigate::Cloud(CloudView::Agents)),
                view::Action::UsageScope(scope) => this.scope = scope,
                view::Action::UsageSplit(split) => this.split = split,
                view::Action::SaveLimits
                | view::Action::ResetLimits
                | view::Action::LimitMenu(_)
                | view::Action::EditMemberLimit(_)
                | view::Action::MemberDefault(_)
                | view::Action::MemberNoLimit(_) => this.limit_action(action, cx),
            }
            cx.notify();
        };
        let content = match self.view {
            CloudView::Compute => {
                let machines = self.machines(cx);
                view::compute(&data, &machines, cx, action)
            }
            CloudView::Billing => {
                let phones = self.phones_card(&theme, cx);
                view::billing(
                    &data,
                    view::Inputs {
                        cap: self.cap.clone().into_any_element(),
                        limits: (!data.personal)
                            .then(|| self.limit_inputs.clone().map(|i| i.into_any_element())),
                        viewport: window.viewport_size(),
                    },
                    &self.credit_focus,
                    cx,
                    action,
                )
                .when_some(phones, |content, card| content.child(card))
            }
            _ => {
                let access = self.state.read(cx).cloud_access();
                let subscribed = access.settled().then(|| access.subscribed());
                self.repository_panel.update(cx, |panel, cx| {
                    panel.set_usage(false, None, cx);
                    panel.set_cloud_subscribed(subscribed, cx);
                });
                let setup_overview = (self.view == CloudView::Overview)
                    .then(|| self.setup_overview_card(&theme, subscribed, cx));
                div()
                    .when_some(setup_overview, |d, card| {
                        d.child(
                            div()
                                .mb(px(zuse_viewport::cloud_settings::kit::SECTION_GAP))
                                .child(card),
                        )
                    })
                    .child(self.repository_panel.clone())
                    .when(self.view == CloudView::Overview, |d| {
                        d.child(
                            div()
                                .mt(px(zuse_viewport::cloud_settings::kit::SECTION_GAP))
                                .child(desktop_preference(&theme, cx)),
                        )
                    })
                    // Slack connections start cloud tasks, so they sit with the
                    // computer overview, once first-run setup is out of the way.
                    .when(self.view == CloudView::Overview, |d| {
                        d.child(div().mt(px(24.)).child(self.slack_panel.clone()))
                    })
            }
        };
        body = body.child(content.mt(px(if self.view == CloudView::Compute {
            4.
        } else {
            20.
        })));
        div()
            .id("cloud-billing-settings")
            .size_full()
            .overflow_y_scroll()
            .child(body)
            .into_any_element()
    }
}
impl CloudBillingPage {
    /// Setup checklist overview on Settings -> Cloud: shows completed vs remaining steps
    /// and lets the user launch the guided onboarding flow at any time.
    fn setup_overview_card(
        &self,
        theme: &Theme,
        subscribed: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_viewport::cloud_settings::kit;
        let status = self.repository_panel.read(cx).setup_checklist_status();
        let slack_done = self.slack_panel.read(cx).summary().connections > 0;
        let plan_done = subscribed == Some(true);
        let repos_done = status.github_connected && status.has_repositories;
        let steps: [(&str, &str, bool, Option<CloudView>, &str); 5] = [
            (
                "Cloud plan",
                if plan_done {
                    "Active Cloud subscription"
                } else {
                    "Choose a plan to run cloud machines"
                },
                plan_done,
                Some(CloudView::Billing),
                "Choose plan",
            ),
            (
                "GitHub & repositories",
                if repos_done {
                    "GitHub connected and repositories added"
                } else if status.github_connected {
                    "GitHub connected — add a repository"
                } else {
                    "Connect GitHub and pick repositories for cloud tasks"
                },
                repos_done,
                Some(CloudView::Repositories),
                "Set up",
            ),
            (
                "AI agent accounts",
                if status.has_agents {
                    "Agent account connected"
                } else {
                    "Connect Claude, Codex, or another agent for cloud runs"
                },
                status.has_agents,
                Some(CloudView::Agents),
                "Connect",
            ),
            (
                "Base machine image",
                if status.base_ready {
                    "Base machine configured"
                } else {
                    "Configure base tools and build your machine image"
                },
                status.base_ready,
                Some(CloudView::Machine),
                "Configure",
            ),
            (
                "Slack or Discord",
                if slack_done {
                    "Chat connector linked"
                } else {
                    "Optional: start and track cloud tasks from Slack or Discord"
                },
                slack_done,
                None,
                "Connect",
            ),
        ];
        let done_count = steps.iter().filter(|s| s.2).count();
        let total = steps.len();
        let mut rows = div().flex().flex_col();
        for (idx, (title, detail, done, target, cta)) in steps.into_iter().enumerate() {
            let dot_color = if done { theme.accent } else { theme.text_faint };
            let right: AnyElement = if done {
                div()
                    .text_xs()
                    .text_color(theme.text_muted)
                    .child("Done")
                    .into_any_element()
            } else if let Some(view) = target {
                div()
                    .id(SharedString::from(format!("cloud-setup-step-{idx}")))
                    .cursor_pointer()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.text)
                    .hover(|s| s.bg(theme.surface_raised_hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(Navigate::Cloud(view));
                    }))
                    .child(cta)
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("cloud-setup-step-{idx}")))
                    .cursor_pointer()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.text)
                    .hover(|s| s.bg(theme.surface_raised_hover))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(Navigate::StartOnboarding(Some("anywhere")));
                    }))
                    .child(cta)
                    .into_any_element()
            };
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .when(idx > 0, |d| d.border_t_1().border_color(theme.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(div().size(px(8.)).rounded_full().flex_none().bg(dot_color))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(if done {
                                                theme.text_muted
                                            } else {
                                                theme.text
                                            })
                                            .child(title),
                                    )
                                    .child(
                                        div().text_xs().text_color(theme.text_faint).child(detail),
                                    ),
                            ),
                    )
                    .child(right),
            );
        }
        let run_guide = div()
            .id("cloud-setup-run-guide")
            .cursor_pointer()
            .px(px(10.))
            .py(px(5.))
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text)
            .hover(|s| s.bg(theme.surface_raised_hover))
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(Navigate::StartOnboarding(Some("repositories")));
            }))
            .child(if done_count == total {
                "Re-run setup guide"
            } else {
                "Run setup guide"
            })
            .into_any_element();
        let subtitle = format!("{done_count} of {total} steps completed");
        kit::section(
            "Cloud setup checklist",
            subtitle,
            Some(run_guide),
            div()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface)
                .child(rows),
        )
        .into_any_element()
    }

    /// The Slack panel on the Overview.
    pub fn slack_panel(&self) -> &Entity<zuse_viewport::slack_settings::SlackPanel> {
        &self.slack_panel
    }
    /// The shared Cloud panel: repositories, the machine and its image.
    pub fn repository_panel(&self) -> &Entity<zuse_viewport::cloud_repositories::RepositoryPanel> {
        &self.repository_panel
    }
    /// Lends the shared panels to the unified onboarding, bound to the
    /// account and workspace in the foreground.
    pub fn onboarding_panels(
        &mut self,
        cx: &mut Context<Self>,
    ) -> (
        Entity<zuse_viewport::cloud_repositories::RepositoryPanel>,
        Entity<zuse_viewport::slack_settings::SlackPanel>,
    ) {
        let owner = active_owner(self.state.read(cx));
        let access = self.state.read(cx).cloud_access();
        let subscribed = access.settled().then(|| access.subscribed());
        self.repository_panel.update(cx, |panel, cx| {
            panel.bind_owner(owner.clone(), cx);
            panel.set_cloud_subscribed(subscribed, cx);
        });
        self.slack_panel
            .update(cx, |panel, cx| panel.bind_owner(owner, cx));
        (self.repository_panel.clone(), self.slack_panel.clone())
    }
    /// Names each cloud computer by the chat it ran, for the usage map.
    fn machines(
        &self,
        cx: &App,
    ) -> std::collections::BTreeMap<String, zuse_viewport::cloud_billing_view::Machine> {
        let state = self.state.read(cx);
        self.workspaces
            .iter()
            .filter_map(|w| {
                let id = w["workspaceId"].as_str()?.to_owned();
                let branch = w["branch"].as_str().unwrap_or("").to_owned();
                let chat = w["initialSessionId"]
                    .as_str()
                    .and_then(|session| {
                        state
                            .chats
                            .iter()
                            .find(|c| c.id == session || c.id.ends_with(session))
                    })
                    .or_else(|| {
                        w["chatId"].as_str().and_then(|chat| {
                            state
                                .chats
                                .iter()
                                .find(|c| c.id == chat || c.id.ends_with(chat))
                        })
                    });
                let title =
                    usage_chat_title(w["title"].as_str(), chat.and_then(|c| c.title.as_deref()))
                        .to_owned();
                let detail = match w["state"].as_str() {
                    Some("deleted") => format!("{branch} · deleted"),
                    _ => branch,
                };
                Some((
                    id,
                    zuse_viewport::cloud_billing_view::Machine {
                        title,
                        detail: detail.trim_start_matches(" · ").to_owned(),
                    },
                ))
            })
            .collect()
    }
}

/// Slack's agent row uses the app's model picker, bound to the cloud offers
/// (connected agents and credit models). Picks go to the panel; the panel's
/// saved choice goes back to the picker.
fn slack_agent_picker(
    state: &Entity<AppState>,
    panel: &Entity<zuse_viewport::slack_settings::SlackPanel>,
    cx: &mut Context<CloudBillingPage>,
) -> Entity<crate::pickers::Pickers> {
    let picker = cx.new(|cx| {
        crate::pickers::Pickers::new_for_cloud_choice(
            state.clone(),
            slack_chat_config(&Default::default()),
            cx,
        )
    });
    cx.subscribe(
        &picker,
        |this, _, picked: &crate::pickers::AutomationModelPicked, cx| {
            let choice = slack_choice(&picked.0);
            this.slack_panel
                .update(cx, |panel, cx| panel.set_agent_choice(choice, cx));
        },
    )
    .detach();
    let bound = picker.clone();
    cx.observe(panel, move |_, panel, cx| {
        if let Some(choice) = panel.read(cx).choice().cloned() {
            bound.update(cx, |picker, cx| {
                picker.set_automation_target(slack_chat_config(&choice), None, cx)
            });
        }
    })
    .detach();
    let view: AnyView = picker.clone().into();
    panel.update(cx, |panel, cx| panel.set_agent_picker(Some(view), cx));
    picker
}

/// A Slack agent choice as the picker's bound config. Older Slack links
/// saved Claude Code as `claude`.
fn slack_chat_config(
    choice: &zuse_viewport::slack_settings::AgentChoice,
) -> zuse_protocol::ChatConfig {
    let agent = if choice.agent == "claude" {
        "claude-code"
    } else {
        choice.agent.as_str()
    };
    zuse_protocol::ChatConfig {
        harness: zuse_protocol::HarnessId::try_from(agent.to_owned())
            .unwrap_or(zuse_protocol::HarnessId::ClaudeCode),
        model: Some(choice.model.clone()).filter(|m| !m.is_empty()),
        reasoning: None,
        model_options: Default::default(),
        sandbox: Default::default(),
        plan: false,
    }
}

/// A pick as the agent and model Slack saves; the server turns them into
/// a Launch choice from the member's offers.
fn slack_choice(config: &zuse_protocol::ChatConfig) -> zuse_viewport::slack_settings::AgentChoice {
    zuse_viewport::slack_settings::AgentChoice {
        agent: String::from(config.harness),
        model: config.model.clone().unwrap_or_default(),
    }
}

fn usage_chat_title<'a>(saved: Option<&'a str>, local: Option<&'a str>) -> &'a str {
    saved
        .filter(|title| !title.trim().is_empty())
        .or_else(|| local.filter(|title| !title.trim().is_empty()))
        .unwrap_or("Untitled chat")
}

/// Settings → Cloud computer: the Desktop switch, in the same section and
/// row style as the rest of the overview.
pub(crate) fn desktop_preference(theme: &Theme, cx: &App) -> Div {
    use zuse_viewport::cloud_settings::kit;
    let enabled = crate::settings::current(cx).cloud_desktop_enabled;
    let switch = widgets::toggle_switch(theme, enabled, "cloud-desktop-enabled")
        .id("cloud-desktop-enabled")
        .debug_selector(|| "cloud-desktop-enabled".to_owned())
        .role(Role::Switch)
        .tab_index(0)
        .aria_label("Desktop")
        .aria_toggled(if enabled {
            Toggled::True
        } else {
            Toggled::False
        })
        .cursor_pointer()
        .on_key_down(|event: &KeyDownEvent, _, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                cx.stop_propagation();
            }
        })
        .on_click(|_, _, cx| {
            crate::settings::update(crate::settings::SavePolicy::Immediate, cx, |s| {
                s.cloud_desktop_enabled = !s.cloud_desktop_enabled
            });
            cx.refresh_windows();
        });
    kit::section(
        "Computer",
        "Optional apps on your cloud computers.",
        None,
        kit::row_item(
            true,
            Some(kit::icon_tile("monitor", 28.).into_any_element()),
            "Desktop",
            "Watch and control your cloud computer's screen",
            Some(switch.into_any_element()),
        ),
    )
}
