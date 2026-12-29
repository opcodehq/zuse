//! Sidebar account and provider limits, shared by both hosts.
use crate::localization::message as tr;
use crate::tooltip::TooltipExt as _;
use crate::{
    assets::icon, creation_style as ui, palette, privacy::SensitiveText, settings_style as s,
};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};
use zuse_i18n::messages as msg;
use zuse_protocol::{AgentAccount, AgentAccountsSnapshot, HarnessId, methods};

#[derive(Clone, PartialEq)]
pub struct Properties {
    pub account: Option<Value>,
    pub available: bool,
    pub target: Option<String>,
    pub working: usize,
}
pub enum Event {
    Call {
        id: u64,
        method: &'static str,
        params: Value,
    },
    Cancel(u64),
    CloudSettings,
    FullUsage,
}
/// A control's side in the stacked layout.
pub const STACKED_SIZE: f32 = 36.;

type Owner = (String, Option<String>);
pub struct SidebarControls {
    properties: Properties,
    owner: Option<Owner>,
    next: u64,
    requests: BTreeMap<u64, (&'static str, Option<Owner>)>,
    subscribed: Option<bool>,
    plan_error: Option<String>,
    account_error: Option<String>,
    accounts: AgentAccountsSnapshot,
    usage_loaded_at: Option<web_time::Instant>,
    usage_error: Option<String>,
    usage_open: bool,
    restore_usage_focus: bool,
    active: usize,
    detail: Option<usize>,
    account_focus: FocusHandle,
    usage_focus: FocusHandle,
    menu_focus: FocusHandle,
    usage_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    menu_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    detail_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Workspace switcher shown in the account slot once signed in.
    workspace: Option<(Entity<crate::workspace_team::TeamCard>, Subscription)>,
    /// Lay the controls out as a column of square icons.
    stacked: bool,
}
impl EventEmitter<Event> for SidebarControls {}
impl SidebarControls {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            properties: Properties {
                account: None,
                available: false,
                target: None,
                working: 0,
            },
            owner: None,
            next: 0,
            requests: Default::default(),
            subscribed: None,
            plan_error: None,
            account_error: None,
            accounts: Default::default(),
            usage_loaded_at: None,
            usage_error: None,
            usage_open: false,
            restore_usage_focus: false,
            active: 0,
            detail: None,
            account_focus: cx.focus_handle().tab_stop(true),
            usage_focus: cx.focus_handle().tab_stop(true),
            menu_focus: cx.focus_handle(),
            usage_bounds: Default::default(),
            menu_bounds: Default::default(),
            detail_bounds: Default::default(),
            workspace: None,
            stacked: false,
        }
    }
    /// The controls as a column of square icons, for a narrow icon column.
    /// It has no room for text, so the working-agents count is left out.
    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }
    pub fn set_stacked(&mut self, stacked: bool, cx: &mut Context<Self>) {
        if self.stacked != stacked {
            self.stacked = stacked;
            cx.notify();
        }
    }
    /// Lend the host's workspace card to the footer. The account slot then
    /// shows the workspace switcher, and plan actions move into its menu.
    pub fn set_workspace_switcher(
        &mut self,
        card: Option<Entity<crate::workspace_team::TeamCard>>,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .as_ref()
            .map(|(current, _)| current.entity_id())
            == card.as_ref().map(|card| card.entity_id())
        {
            return;
        }
        self.workspace = card.map(|card| {
            let observed = cx.observe(&card, |_, _, cx| cx.notify());
            (card, observed)
        });
        cx.notify();
    }
    /// Compact workspace switcher for the footer's leading slot, once signed in.
    /// Plan actions that the account button used to run live in its menu.
    fn workspace_switcher(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let card = self.workspace_switcher_card()?;
        if self.owner.is_none() || self.properties.account.is_none() {
            return None;
        }
        let label = account_plan_label(true, self.subscribed, self.plan_error.is_some());
        let upgrade = self.subscribed == Some(false) && self.plan_error.is_none();
        let mut menu = self.account_menu(label, upgrade, cx);
        if card.read(cx).billing_restricted() {
            menu.plan = None;
        }
        Some(crate::workspace_team::TeamCard::switcher(&card, menu, cx))
    }
    pub(super) fn workspace_switcher_card(
        &self,
    ) -> Option<Entity<crate::workspace_team::TeamCard>> {
        self.workspace.as_ref().map(|(card, _)| card.clone())
    }
    fn account_menu(
        &self,
        label: &str,
        upgrade: bool,
        cx: &mut Context<Self>,
    ) -> crate::workspace_team::AccountMenu {
        let user = self.properties.account.as_ref().map(|a| &a["user"]);
        let email = user
            .and_then(|u| u["email"].as_str())
            .filter(|e| !e.is_empty())
            .map(|e| SharedString::from(e.to_owned()));
        let name = user
            .and_then(|u| u["name"].as_str())
            .filter(|n| !n.is_empty())
            .map(|n| SharedString::from(n.to_owned()));
        let plan_label = match label {
            "Free" => Some("Upgrade to Cloud"),
            "Cloud" => Some("Cloud plan"),
            "Account" => Some("Plan and billing"),
            _ => None,
        };
        let entity = cx.entity().downgrade();
        crate::workspace_team::AccountMenu {
            identity: name.or_else(|| email.clone()),
            email,
            plan: plan_label.map(|label| {
                let action: Rc<dyn Fn(&mut Window, &mut App)> = Rc::new(move |_, cx| {
                    let _ = entity.update(cx, |this, cx| this.account_action(cx));
                });
                (SharedString::from(label), action)
            }),
            upgrade,
            stacked: self.stacked,
        }
    }
    pub fn set_properties(&mut self, properties: Properties, cx: &mut Context<Self>) {
        if self.properties == properties {
            return;
        }
        let owner = properties.account.as_ref().and_then(|a| {
            Some((
                a["user"]["id"].as_str()?.to_owned(),
                a["orgId"].as_str().map(str::to_owned),
            ))
        });
        let account_changed = owner != self.owner;
        let target_changed = properties.target != self.properties.target;
        if account_changed || target_changed || !properties.available {
            self.restore_usage_focus |= self.usage_open;
            for id in self.requests.keys().copied().collect::<Vec<_>>() {
                cx.emit(Event::Cancel(id));
            }
            self.requests.clear();
            self.usage_loaded_at = None;
            self.accounts = Default::default();
            self.usage_error = None;
            self.usage_open = false;
            self.detail = None;
        }
        if account_changed || !properties.available {
            self.subscribed = None;
            self.plan_error = None;
            self.account_error = None;
        }
        self.owner = owner;
        self.properties = properties;
        if crate::cloud_gate::enabled()
            && self.owner.is_some()
            && self.properties.available
            && (account_changed || self.subscribed.is_none())
            && !self.pending("plan")
        {
            self.request("plan", methods::CLOUD_BILLING_ENTITLEMENTS, json!({}), cx);
        }
        cx.notify();
    }
    /// Sync live plan status pushed from the account event stream without waiting for a restart.
    pub fn sync_subscribed(&mut self, subscribed: Option<bool>, cx: &mut Context<Self>) {
        let Some(subscribed) = subscribed else {
            return;
        };
        if self.owner.is_none() || !self.properties.available {
            return;
        }
        if self.subscribed != Some(subscribed) || self.plan_error.is_some() {
            self.subscribed = Some(subscribed);
            self.plan_error = None;
            cx.notify();
        }
    }
    /// Read the Cloud plan again if it is not known, when the window regains
    /// focus. A known one is kept current by [`Self::sync_subscribed`].
    pub fn retry_plan(&mut self, cx: &mut Context<Self>) {
        if crate::cloud_gate::enabled()
            && (self.subscribed.is_none() || self.plan_error.is_some())
            && self.owner.is_some()
            && self.properties.available
            && !self.pending("plan")
        {
            self.request("plan", methods::CLOUD_BILLING_ENTITLEMENTS, json!({}), cx);
        }
    }
    fn pending(&self, kind: &str) -> bool {
        self.requests.values().any(|(k, _)| *k == kind)
    }
    fn request(
        &mut self,
        kind: &'static str,
        method: &'static str,
        mut params: Value,
        cx: &mut Context<Self>,
    ) {
        if !self.properties.available || self.pending(kind) {
            return;
        }
        if kind == "plan" {
            let Some((account, organization)) = &self.owner else {
                return;
            };
            params["expectedAccountId"] = json!(account);
            params["expectedOrganizationId"] = json!(organization);
            if organization.is_some() {
                params["subscriptionStatusOnly"] = json!(true);
            }
        }
        self.next += 1;
        let id = self.next;
        self.requests.insert(id, (kind, self.owner.clone()));
        cx.emit(Event::Call { id, method, params });
        cx.notify();
    }
    pub fn receive(&mut self, id: u64, result: Result<Value, String>, cx: &mut Context<Self>) {
        let Some((kind, owner)) = self.requests.remove(&id) else {
            return;
        };
        if owner != self.owner {
            return;
        }
        let result = result.and_then(|value| {
            if kind == "plan"
                && !owner.as_ref().is_some_and(|(a, o)| {
                    value["accountId"].as_str() == Some(a.as_str())
                        && value["organizationId"].as_str() == o.as_deref()
                })
            {
                Err("The account changed. Reopen Cloud settings to refresh.".into())
            } else {
                Ok(value)
            }
        });
        match (kind, result) {
            ("plan", Ok(value)) => {
                self.subscribed = zuse_model::cloud_billing::cloud_subscribed(
                    &value["data"],
                    chrono::Utc::now().timestamp_millis(),
                );
                self.plan_error = self
                    .subscribed
                    .is_none()
                    .then(|| "The Cloud plan is unavailable. Open Cloud settings to retry.".into());
            }
            ("plan", Err(error)) => self.plan_error = Some(error),
            ("usage", Ok(value)) => match serde_json::from_value(value) {
                Ok(accounts) => {
                    if !usage_providers(&self.accounts)
                        .map(|(_, _, account)| account.harness)
                        .eq(usage_providers(&accounts).map(|(_, _, account)| account.harness))
                    {
                        self.active = usize::MAX;
                        self.detail = None;
                        self.detail_bounds.set(None);
                    }
                    self.accounts = accounts;
                    self.usage_loaded_at = Some(web_time::Instant::now());
                    self.usage_error = None;
                }
                Err(_) => {
                    self.usage_error =
                        Some("Could not read provider usage. Refresh to retry.".into())
                }
            },
            ("usage", Err(error)) => {
                self.usage_loaded_at = Some(web_time::Instant::now());
                self.usage_error = Some(error);
            }
            ("signin", Ok(value)) => {
                if let Some(url) = crate::onboarding::sign_in_url(&value) {
                    cx.open_url(url);
                } else {
                    self.account_error =
                        Some("No secure sign-in link was returned. Open Settings to retry.".into());
                }
            }
            (_, Err(error)) => self.account_error = Some(error),
            _ => {}
        }
        cx.notify();
    }
    pub fn interrupted(&mut self, cx: &mut Context<Self>) {
        for id in self.requests.keys().copied().collect::<Vec<_>>() {
            cx.emit(Event::Cancel(id));
        }
        self.requests.clear();
        self.usage_loaded_at = None;
        self.restore_usage_focus |= self.usage_open;
        self.usage_open = false;
        self.detail = None;
        self.properties.available = false;
        self.subscribed = None;
        self.plan_error = None;
        cx.notify();
    }
    fn account_action(&mut self, cx: &mut Context<Self>) {
        if !crate::cloud_gate::enabled()
            || !self.properties.available
            || self.properties.account.is_none()
            || self
                .properties
                .account
                .as_ref()
                .is_some_and(|a| a["login"].is_object())
            || self.pending("signin")
        {
            return;
        }
        self.account_error = None;
        if self.owner.is_none() {
            self.request("signin", methods::CLOUD_ACCOUNT_SIGN_IN, json!({}), cx);
        } else {
            // Plans are chosen in one place: Settings → Billing.
            cx.emit(Event::CloudSettings);
        }
    }
    fn load_usage(&mut self, force: bool, cx: &mut Context<Self>) {
        let retry = self.usage_error.is_some()
            || usage_providers(&self.accounts).any(|(_, _, account)| {
                account.usage_error.is_some() || account.usage_windows.is_empty()
            });
        let stale = self
            .usage_loaded_at
            .is_none_or(|at| at.elapsed().as_secs() >= if retry { 5 } else { 60 });
        if (stale || force) && !self.pending("usage") {
            let mut params = json!({"forceUsage":force,"manual":force});
            if let Some(target) = &self.properties.target {
                params["targetDeviceId"] = json!(target);
            }
            self.request("usage", methods::LIST_AGENT_ACCOUNTS, params, cx);
        }
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.usage_open = false;
        self.detail = None;
        self.detail_bounds.set(None);
        self.menu_bounds.set(None);
        window.focus(&self.usage_focus, cx);
        cx.notify();
    }
    pub fn dismiss_on_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.usage_open {
            return false;
        }
        self.close(window, cx);
        true
    }
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.usage_open {
            self.close(window, cx);
        } else {
            self.usage_open = true;
            self.active = usize::MAX;
            self.detail = None;
            self.load_usage(false, cx);
            window.focus(&self.menu_focus, cx);
            cx.notify();
        }
    }
    fn usage_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let provider_count = usage_providers(&self.accounts).count();
        let count = provider_count + 2;
        match e.keystroke.key.as_str() {
            "escape" | "tab" => {
                self.close(window, cx);
                if e.keystroke.key == "tab" {
                    return;
                }
            }
            "up" => {
                self.active = if self.active == usize::MAX {
                    count - 1
                } else {
                    (self.active + count - 1) % count
                };
                self.detail = None;
            }
            "down" => {
                self.active = if self.active == usize::MAX {
                    0
                } else {
                    (self.active + 1) % count
                };
                self.detail = None;
            }
            "home" => {
                self.active = 0;
                self.detail = None;
            }
            "end" => {
                self.active = count - 1;
                self.detail = None;
            }
            "left" => self.detail = None,
            "right" | "enter" | "space" if self.active < provider_count => {
                self.detail = Some(self.active)
            }
            "enter" | "space" if self.active == provider_count => self.load_usage(true, cx),
            "enter" | "space" if self.active == provider_count + 1 => {
                self.close(window, cx);
                cx.emit(Event::FullUsage);
            }
            "enter" | "space" => {}
            _ => return,
        }
        if self.detail.is_none() {
            self.detail_bounds.set(None);
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn provider_detail(
        &self,
        name: &str,
        glyph: &'static str,
        account: &AgentAccount,
    ) -> AnyElement {
        // Compact: name and plan share one line, and the windows sit close.
        let mut view = menu_surface(248.).px(px(10.)).pt(px(8.)).pb(px(6.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .pb(px(2.))
                .child(icon(glyph).size(px(14.)))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::MEDIUM)
                                .child(SensitiveText::new(name.to_owned())),
                        )
                        .child(
                            usage_meta(
                                account
                                    .plan_label
                                    .clone()
                                    .unwrap_or_else(|| "Usage limits".into()),
                            )
                            .text_size(px(11.))
                            .line_height(px(14.85)),
                        ),
                ),
        );
        if let Some(error) = &account.usage_error {
            view = view.child(
                div()
                    .text_size(px(12.))
                    .pb(px(4.))
                    .child(SensitiveText::new(error.clone())),
            );
        }
        if !account.usage_windows.is_empty() {
            for window in &account.usage_windows {
                let used = window.used_fraction.clamp(0., 1.);
                let left = ((1. - used) * 100.).round() as u32;
                let reset = window
                    .resets_at
                    .map(|at| {
                        let minutes = (at - chrono::Utc::now()).num_minutes().max(0);
                        if at <= chrono::Utc::now() {
                            "Reset unavailable".into()
                        } else if minutes >= 1440 {
                            format!("Resets in {}d {}h", minutes / 1440, (minutes / 60) % 24)
                        } else if minutes >= 60 {
                            format!("Resets in {}h {:02}m", minutes / 60, minutes % 60)
                        } else {
                            format!("Resets in {minutes}m")
                        }
                    })
                    .unwrap_or_else(|| "Reset unavailable".into());
                view = view.child(
                    div()
                        .pt(px(6.))
                        .pb(px(2.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(window.label.clone()),
                                )
                                .child(
                                    usage_meta(format!("{left}% left"))
                                        .text_size(px(12.))
                                        .line_height(px(16.)),
                                ),
                        )
                        .child(dither_meter(left as f32, used >= 0.8))
                        .child(usage_meta(reset).text_size(px(11.)).line_height(px(14.85))),
                );
            }
        } else if account.usage_error.is_none() {
            view = view.child(
                div()
                    .py(px(12.))
                    .text_size(px(12.))
                    .text_center()
                    .text_color(usage_muted())
                    .child(if self.pending("usage") {
                        "Loading usage…"
                    } else {
                        "Usage limits are unavailable for this account."
                    }),
            );
        }
        let bounds = self.detail_bounds.clone();
        crate::glass::menu(
            view.child(
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            ),
        )
        .into_any_element()
    }
    fn usage_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let menu_bounds = self.menu_bounds.clone();
        let detail_bounds = self.detail_bounds.clone();
        let measured = self.menu_bounds.clone();
        let mut menu = menu_surface(288.)
            .p(px(3.))
            .id("sidebar-usage-menu")
            .role(Role::Menu)
            .track_focus(&self.menu_focus)
            .occlude()
            .capture_key_down(cx.listener(Self::usage_key))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                if ![menu_bounds.get(), detail_bounds.get()]
                    .iter()
                    .flatten()
                    .any(|b| b.contains(&e.position))
                {
                    this.close(window, cx);
                }
            }))
            .child(
                canvas(move |b, _, _| measured.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr(cx, msg::usage::usage_dashboard_usage_limits)),
            );
        if let Some(error) = &self.usage_error {
            menu = menu.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .child(SensitiveText::new(error.clone())),
            );
        }
        if self.pending("usage") {
            menu = menu.child(
                usage_meta("Loading usage…")
                    .px(px(8.))
                    .py(px(4.))
                    .text_size(px(12.)),
            );
        }
        let providers = usage_providers(&self.accounts).enumerate();
        let provider_count = usage_providers(&self.accounts).count();
        for (i, (name, glyph, account)) in providers {
            let summary = account.usage_windows.first().map(|w| {
                format!(
                    "{}% left",
                    ((1. - w.used_fraction.clamp(0., 1.)) * 100.).round() as u32
                )
            });
            let mut option = div()
                .id(("sidebar-usage-provider", i))
                .role(Role::MenuItem)
                .tab_index(0)
                .relative()
                .h(px(28.))
                .min_w_0()
                .flex()
                .items_center()
                .px(px(8.))
                .gap(px(8.))
                .rounded(px(10.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(usage_text())
                .cursor_pointer()
                .hover(|v| v.bg(usage_hover()))
                .child(icon(glyph).size(px(14.)).mx(px(-2.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SensitiveText::new(name.clone())),
                )
                .when(self.active == i, |v| v.bg(usage_active()))
                .when_some(summary, |v, label| {
                    // Dimmed while it can't be brought up to date.
                    let old = account.usage_error.is_some();
                    v.child(
                        usage_meta(label)
                            .text_size(px(11.))
                            .when(old, |v| v.opacity(0.6)),
                    )
                })
                .child(
                    icon("alt-arrow-right")
                        .size(px(16.))
                        .mr(px(-2.))
                        .opacity(0.8),
                )
                .on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered {
                        this.active = i;
                        this.detail = Some(i);
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active = i;
                    this.detail = Some(i);
                    cx.notify();
                }));
            if self.detail == Some(i) {
                option = option.child(
                    div().absolute().left_full().top(px(-5.)).child(deferred(
                        anchored()
                            .anchor(Anchor::TopLeft)
                            .snap_to_window_with_margin(px(8.))
                            .child(self.provider_detail(&name, glyph, account)),
                    )),
                );
            }
            menu = menu.child(option);
        }
        crate::glass::menu(
            menu.child(ui::separator().bg(usage_border()))
                .child(
                    usage_option("sidebar-usage-refresh", "Refresh usage", "refresh")
                        .role(Role::MenuItem)
                        .when(self.active == provider_count, |v| v.bg(usage_active()))
                        .when(self.pending("usage"), |v| v.opacity(0.5))
                        .on_click(cx.listener(|this, _, _, cx| this.load_usage(true, cx))),
                )
                .child(
                    usage_option("sidebar-usage-accounts", "Full usage", "analytics")
                        .role(Role::MenuItem)
                        .when(self.active == provider_count + 1, |v| v.bg(usage_active()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close(window, cx);
                            cx.emit(Event::FullUsage);
                        })),
                ),
        )
        .into_any_element()
    }
}
mod render;

fn account_short_label(account: &AgentAccount) -> String {
    account
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or_else(|| {
            account
                .email
                .as_deref()
                .and_then(|email| email.split('@').next())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or(&account.id)
        .to_owned()
}

fn usage_providers(
    accounts: &AgentAccountsSnapshot,
) -> impl Iterator<Item = (String, &'static str, &AgentAccount)> {
    let mut rows = Vec::new();
    for (harness, name, glyph) in [
        (HarnessId::ClaudeCode, "Claude", "claude-mark"),
        (HarnessId::Codex, "Codex", "openai-mark"),
        (HarnessId::Grok, "Grok", "grok-mark"),
        (HarnessId::Antigravity, "Antigravity", "antigravity-mark"),
        (HarnessId::Gemini, "Gemini", "gemini-mark"),
        (HarnessId::Kiro, "Kiro", "kiro-mark"),
    ] {
        let mut matched: Vec<&AgentAccount> = accounts
            .accounts
            .iter()
            .filter(|account| account.harness == harness)
            .collect();
        // A provider with no active login is disconnected; only show saved
        // accounts for providers that have an active connection.
        if !matched.iter().any(|account| account.active) {
            continue;
        }
        matched.sort_by_key(|account| !account.active);
        let multi = matched.len() > 1;
        let short: Vec<String> = matched.iter().map(|a| account_short_label(a)).collect();
        let unique_short = short
            .iter()
            .enumerate()
            .all(|(i, tag)| !tag.is_empty() && !short[..i].contains(tag));
        for (account, tag) in matched.into_iter().zip(short) {
            let label = if multi {
                let suffix = if unique_short {
                    tag
                } else {
                    account
                        .email
                        .as_deref()
                        .map(zuse_protocol::presentation::masked_email)
                        .unwrap_or(tag)
                };
                format!("{name} · {suffix}")
            } else {
                name.to_owned()
            };
            rows.push((label, glyph, account));
        }
    }
    rows.into_iter()
}
pub fn footer_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .h(px(28.))
        .min_w(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .text_color(palette::rgb(crate::shell::MUTED))
        .cursor_pointer()
        .hover(|v| v.bg(s::frame_bg().opacity(0.6)))
        .focus_visible(|v| v.border_1().border_color(palette::rgb(0x89ca21)))
}
fn dither_meter(left: f32, warning: bool) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(6.))
        .child(crate::dither::meter(
            left / 100.,
            palette::rgb(if warning { 0xfcd34d } else { 0x89ca21 }).into(),
            usage_muted().opacity(0.3),
        ))
}

fn usage_text() -> Hsla {
    palette::usage_menu().map_or_else(|| palette::rgb(crate::shell::TEXT).into(), |c| c.text)
}
fn usage_muted() -> Hsla {
    palette::usage_menu().map_or_else(|| palette::rgb(crate::shell::MUTED).into(), |c| c.muted)
}
fn usage_border() -> Hsla {
    palette::usage_menu().map_or_else(|| palette::rgb(crate::shell::BORDER).into(), |c| c.border)
}
fn usage_hover() -> Hsla {
    palette::usage_menu().map_or_else(s::frame_bg, |c| c.hover)
}
fn usage_active() -> Hsla {
    palette::usage_menu().map_or_else(|| s::frame_bg().opacity(0.6), |c| c.active)
}
fn usage_meta(label: impl Into<SharedString>) -> Div {
    ui::meta(label).text_color(usage_muted())
}
fn usage_option(id: &'static str, label: &'static str, glyph: &str) -> Stateful<Div> {
    let hover = palette::usage_menu().map_or_else(|| s::frame_bg().opacity(0.6), |c| c.hover);
    ui::option_with_colors(id, label, glyph, false, usage_text(), hover, usage_hover())
}

fn menu_surface(width: f32) -> Div {
    if let Some(colors) = palette::usage_menu() {
        return ui::menu(width)
            .relative()
            .bg(colors.surface)
            .border_color(colors.border)
            .text_color(colors.text);
    }
    let dark = !palette::is_light();
    ui::menu(width)
        .relative()
        .border_color(transparent_black())
        .when(dark, |v| v.bg(hsla(132. / 360., 0.05, 0.105, 0.72)))
        .when(dark, |v| {
            v.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(10.))
                    .bg(linear_gradient(
                        180.,
                        linear_color_stop(white().opacity(0.045), 0.),
                        linear_color_stop(white().opacity(0.008), 1.),
                    ))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(white().opacity(0.065)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(8.))
                            .right(px(8.))
                            .h(px(1.))
                            .bg(white().opacity(0.09)),
                    ),
            )
        })
}

fn account_plan_label(signed_in: bool, subscribed: Option<bool>, failed: bool) -> &'static str {
    if !signed_in {
        "Sign in"
    } else if failed {
        "Account"
    } else {
        match subscribed {
            Some(true) => "Cloud",
            Some(false) => "Free",
            None => "Checking plan",
        }
    }
}

#[cfg(test)]
mod usage_provider_tests {
    use super::{AgentAccountsSnapshot, HarnessId, json, usage_providers};

    #[test]
    fn usage_menu_lists_active_antigravity_without_disconnected_providers() {
        let mut accounts: AgentAccountsSnapshot = serde_json::from_value(json!({
            "accounts": [
                {"id": "claude", "harness": HarnessId::ClaudeCode, "active": true},
                {"id": "google", "harness": HarnessId::Antigravity, "active": true},
                {"id": "old-kiro", "harness": HarnessId::Kiro, "active": false}
            ],
            "warnings": []
        }))
        .unwrap();
        let names: Vec<_> = usage_providers(&accounts)
            .map(|(name, _, _)| name)
            .collect();
        assert_eq!(names, ["Claude", "Antigravity"]);

        accounts
            .accounts
            .retain(|account| account.harness != HarnessId::Antigravity);
        let names: Vec<_> = usage_providers(&accounts)
            .map(|(name, _, _)| name)
            .collect();
        assert_eq!(names, ["Claude"]);
    }

    #[test]
    fn usage_menu_lists_all_accounts_for_multi_account_provider() {
        let accounts: AgentAccountsSnapshot = serde_json::from_value(json!({
            "accounts": [
                {"id": "a1", "harness": HarnessId::ClaudeCode, "displayName": "personal", "active": true},
                {"id": "a2", "harness": HarnessId::ClaudeCode, "displayName": "legion", "active": false}
            ],
            "warnings": []
        }))
        .unwrap();
        let names: Vec<_> = usage_providers(&accounts)
            .map(|(name, _, _)| name)
            .collect();
        assert_eq!(names, ["Claude · personal", "Claude · legion"]);
    }
}
