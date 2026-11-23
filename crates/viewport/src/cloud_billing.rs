//! Account-scoped Cloud usage controls; requests always use the host authority.
use super::*;
use zuse_model::cloud_billing::{cap_dollars, cap_micros};
use zuse_protocol::cloud_billing::{
    BillingSummary, BillingUsageItem, BillingUsagePage, MemberLimit, MemberLimits,
};
#[derive(Default)]
pub(super) struct Billing {
    pub(super) tab: crate::cloud_settings::Tab,
    owner: Option<(String, Option<String>)>,
    requests: HashMap<u64, (&'static str, Option<(String, Option<String>)>)>,
    subscribed: Option<bool>,
    catalog: Option<zuse_protocol::cloud_billing::plans::PlanCatalog>,
    credits: Option<zuse_protocol::cloud_billing::PrepaidBalance>,
    credit_amount: Option<i64>,
    credit_error: Option<String>,
    summary: Option<BillingSummary>,
    items: Vec<BillingUsageItem>,
    cursor: Option<String>,
    workspaces: Vec<Value>,
    history_open: bool,
    error: Option<String>,
    notice: Option<String>,
    cap_request: Option<(i64, String)>,
    /// Per-member limits; `None` when not loaded or not visible to this member.
    member_limits: Option<MemberLimits>,
    /// Membership whose own limit is being edited.
    limit_member: Option<String>,
    /// Member row whose ⋯ menu is open.
    limit_menu: Option<usize>,
    scope: crate::cloud_billing_view::Scope,
    split: crate::cloud_billing_view::Split,
}
impl WorkspaceView {
    fn call_billing(&mut self, method: &str, mut params: Value) -> u64 {
        if let Some((account, organization)) = &self.billing.owner {
            params["expectedAccountId"] = json!(account);
            params["expectedOrganizationId"] = json!(organization);
        }
        self.call(method, params)
    }
    pub(super) fn refresh_billing(&mut self, more: bool) {
        if self.billing.owner.is_none() || !self.billing.requests.is_empty() {
            return;
        }
        self.billing.error = None;
        self.billing.notice = None;
        if !more {
            let credit_id = self.call_billing(methods::CLOUD_PREPAID_BALANCE, json!({}));
            self.billing
                .requests
                .insert(credit_id, ("credits", self.billing.owner.clone()));
            let id = self.call_billing(methods::CLOUD_BILLING_ENTITLEMENTS, json!({}));
            self.billing
                .requests
                .insert(id, ("entitlements", self.billing.owner.clone()));
        }
        if !more
            && self
                .billing
                .owner
                .as_ref()
                .is_some_and(|(_, org)| org.is_none())
        {
            let id = self.call_billing(methods::CLOUD_WORKSPACES, json!({}));
            self.billing
                .requests
                .insert(id, ("workspaces", self.billing.owner.clone()));
        }
        if !more
            && self
                .billing
                .owner
                .as_ref()
                .is_some_and(|(_, org)| org.is_some())
        {
            let id = self.call_billing(methods::CLOUD_BILLING_MEMBER_LIMITS, json!({}));
            self.billing
                .requests
                .insert(id, ("limits", self.billing.owner.clone()));
        }
        let summary = self.call_billing(methods::CLOUD_BILLING_SUMMARY, json!({}));
        self.billing
            .requests
            .insert(summary, ("summary", self.billing.owner.clone()));
        let cursor = if more {
            self.billing.cursor.clone()
        } else {
            None
        };
        let usage = self.call_billing(
            methods::CLOUD_BILLING_USAGE,
            json!({"cursor":cursor,"limit":10}),
        );
        self.billing.requests.insert(
            usage,
            (
                if more { "more" } else { "usage" },
                self.billing.owner.clone(),
            ),
        );
    }
    /// The billing portal (`offer: None`) or checkout for a plan offer. While
    /// subscribed, checkout answers with the portal link that switches plans.
    fn open_billing_portal(&mut self, offer: Option<&'static str>, cx: &mut Context<Self>) {
        if self.billing.owner.is_none()
            || self
                .billing
                .requests
                .values()
                .any(|(kind, _)| *kind == "portal")
        {
            return;
        }
        let id = match offer {
            Some(offer) => {
                self.call_billing(methods::CLOUD_BILLING_CHECKOUT, json!({"offerId":offer}))
            }
            None => self.call_billing(methods::CLOUD_BILLING_PORTAL, json!({})),
        };
        self.billing
            .requests
            .insert(id, ("portal", self.billing.owner.clone()));
        self.billing.error = None;
        cx.notify();
    }
    fn refresh_credits(&mut self, buy: bool, cx: &mut Context<Self>) {
        if self.billing.owner.is_none()
            || self
                .billing
                .requests
                .values()
                .any(|(kind, _)| kind.starts_with("credit"))
        {
            return;
        }
        if buy && !self.billing.credits.as_ref().is_some_and(|v| v.available) {
            return;
        }
        let id = self.call_billing(
            if buy {
                methods::CLOUD_PREPAID_CHECKOUT
            } else {
                methods::CLOUD_PREPAID_BALANCE
            },
            if buy {
                json!({"amountCents":self.billing.credit_amount.unwrap_or(2500)})
            } else {
                json!({})
            },
        );
        self.billing.requests.insert(
            id,
            (
                if buy { "credit-checkout" } else { "credits" },
                self.billing.owner.clone(),
            ),
        );
        self.billing.credit_error = None;
        cx.notify();
    }
    fn save_billing_cap(&mut self, cx: &mut Context<Self>) {
        if self.billing.owner.is_none() || !self.billing.requests.is_empty() {
            return;
        }
        let Some(amount) = cap_micros(&self.billing_cap.read(cx).value(cx)) else {
            self.billing.error = Some("Enter a valid nonnegative dollar amount.".into());
            cx.notify();
            return;
        };
        if !self
            .billing
            .cap_request
            .as_ref()
            .is_some_and(|(value, _)| *value == amount)
        {
            self.billing.cap_request = Some((amount, uuid::Uuid::new_v4().to_string()));
        }
        let key = self.billing.cap_request.as_ref().unwrap().1.clone();
        let id = self.call_billing(
            methods::CLOUD_BILLING_CAP,
            json!({"overageCapMicros":amount,"idempotencyKey":key}),
        );
        self.billing
            .requests
            .insert(id, ("cap", self.billing.owner.clone()));
        self.billing.error = None;
        self.billing.notice = None;
        cx.notify();
    }
    /// Machine minutes typed in a limit field: blank is "no limit".
    fn limit_input(&self, index: usize, cx: &App) -> Result<Option<i64>, ()> {
        crate::cloud_billing_view::parse_minutes(&self.billing_limit_inputs[index].read(cx).value(cx))
    }
    /// Send the limits with `change` applied to the current ones.
    fn save_member_limits(
        &mut self,
        change: impl FnOnce(&mut Option<i64>, &mut Vec<MemberLimit>),
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.billing.member_limits.as_ref() else {
            return;
        };
        if self.billing.owner.is_none()
            || self
                .billing
                .requests
                .values()
                .any(|(kind, _)| kind.starts_with("limits"))
        {
            return;
        }
        let mut default = current.default_machine_minutes;
        let mut overrides = current.overrides.clone();
        change(&mut default, &mut overrides);
        let request = zuse_protocol::cloud_billing::MemberLimitsUpdate {
            expected_revision: current.revision,
            default_machine_minutes: default,
            overrides,
        };
        let id = self.call_billing(
            methods::CLOUD_BILLING_MEMBER_LIMITS_UPDATE,
            serde_json::to_value(request).unwrap_or_default(),
        );
        self.billing
            .requests
            .insert(id, ("limits-save", self.billing.owner.clone()));
        self.billing.error = None;
        self.billing.notice = None;
        cx.notify();
    }
    fn invalid_limit(&mut self, cx: &mut Context<Self>) {
        self.billing.error = Some(
            "Enter a whole number of machine minutes, or leave it blank for no limit.".into(),
        );
        cx.notify();
    }
    fn limit_action(&mut self, action: crate::cloud_billing_view::Action, cx: &mut Context<Self>) {
        use crate::cloud_billing_view::Action;
        let members = self.team_card.read(cx).members();
        let row = |this: &Self, index: usize| {
            this.billing.member_limits.as_ref().and_then(|limits| {
                crate::cloud_billing_view::limit_rows(limits, &members)
                    .into_iter()
                    .nth(index)
            })
        };
        if !matches!(action, Action::LimitMenu(_)) {
            self.billing.limit_menu = None;
        }
        match action {
            Action::LimitMenu(index) => self.billing.limit_menu = index,
            Action::SaveLimits => {
                let Ok(default) = self.limit_input(0, cx) else {
                    return self.invalid_limit(cx);
                };
                let member = match self.billing.limit_member.clone() {
                    Some(member) => match self.limit_input(1, cx) {
                        Ok(minutes) => Some((member, minutes)),
                        Err(()) => return self.invalid_limit(cx),
                    },
                    None => None,
                };
                self.save_member_limits(
                    |saved, overrides| {
                        *saved = default;
                        if let Some((member, minutes)) = member {
                            overrides.retain(|o| o.membership_id != member);
                            overrides.push(MemberLimit {
                                membership_id: member,
                                machine_minutes: minutes,
                            });
                        }
                    },
                    cx,
                );
            }
            Action::ResetLimits => {
                let text = self
                    .billing
                    .member_limits
                    .as_ref()
                    .and_then(|limits| limits.default_machine_minutes)
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                self.billing_limit_inputs[0].update(cx, |input, cx| input.set_value(text, cx));
                self.billing.limit_member = None;
                self.billing.error = None;
            }
            Action::EditMemberLimit(index) => {
                let Some(row) = row(self, index) else {
                    return;
                };
                let text = row
                    .limit_machine_minutes
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                self.billing_limit_inputs[1].update(cx, |input, cx| {
                    input.set_value(text, cx);
                    input.focus(cx);
                });
                self.billing.limit_member = Some(row.membership_id);
            }
            Action::MemberDefault(index) | Action::MemberNoLimit(index) => {
                let Some(row) = row(self, index) else {
                    return;
                };
                let no_limit = matches!(action, Action::MemberNoLimit(_));
                let member = row.membership_id;
                self.save_member_limits(
                    |_, overrides| {
                        overrides.retain(|o| o.membership_id != member);
                        if no_limit {
                            overrides.push(MemberLimit {
                                membership_id: member,
                                machine_minutes: None,
                            });
                        }
                    },
                    cx,
                );
            }
            _ => {}
        }
    }
    fn receive_member_limits(&mut self, value: &Value, saved: bool, cx: &mut Context<Self>) {
        match serde_json::from_value::<MemberLimits>(value.clone()) {
            Ok(limits) => {
                let text = limits
                    .default_machine_minutes
                    .map(|m| m.to_string())
                    .unwrap_or_default();
                self.billing_limit_inputs[0].update(cx, |input, cx| input.set_value(text, cx));
                if saved {
                    self.billing.limit_member = None;
                    self.billing.notice = Some("Member limits saved.".into());
                }
                self.billing.member_limits = Some(limits);
            }
            Err(_) => {
                self.billing.error = Some("Cloud billing returned invalid member limits.".into())
            }
        }
    }
    pub(super) fn receive_billing(&mut self, frame: &Value, cx: &mut Context<Self>) -> bool {
        let Some(id) = frame["id"].as_u64() else {
            return false;
        };
        if self
            .pending
            .get(&id)
            .is_some_and(|m| m == methods::CLOUD_ACCOUNT_STATUS)
        {
            if let Some(value) = frame.get("item").or_else(|| frame.get("ok")) {
                let owner = value["user"]["id"]
                    .as_str()
                    .map(|id| (id.to_owned(), value["orgId"].as_str().map(str::to_owned)));
                if self.billing.owner != owner {
                    for id in self.billing.requests.keys().copied().collect::<Vec<_>>() {
                        self.cancel(id);
                    }
                    self.billing = Billing {
                        owner,
                        ..Default::default()
                    };
                    self.billing_cap
                        .update(cx, |input, cx| input.set_value("".into(), cx));
                    for input in &self.billing_limit_inputs {
                        input.update(cx, |input, cx| input.set_value(String::new(), cx));
                    }
                    if self.settings_section == crate::settings_view::Section::Cloud
                        && self.billing.owner.is_some()
                    {
                        self.refresh_billing(false);
                    }
                }
            }
            return false;
        }
        let Some((kind, owner)) = self.billing.requests.remove(&id) else {
            return false;
        };
        self.pending.remove(&id);
        if owner != self.billing.owner {
            return true;
        }
        if let Some(error) = frame["err"].as_str() {
            if kind == "limits" {
                // Only owners, admins and billing members can read member limits.
                self.billing.member_limits = None;
                return true;
            }
            if kind.starts_with("credit") {
                self.billing.credit_error = Some(error.into());
                cx.notify();
                return true;
            }
            if self.billing.subscribed != Some(false)
                || error != "An active cloud billing period is required."
            {
                self.billing.error = Some(error.into());
            }
            cx.notify();
            return true;
        }
        let Some(value) = frame.get("ok") else {
            self.billing.error =
                Some("Cloud billing returned an invalid response. Refresh to retry.".into());
            cx.notify();
            return true;
        };
        if !owner.as_ref().is_some_and(|(account, org)| {
            value["accountId"].as_str() == Some(account.as_str())
                && value["organizationId"].as_str() == org.as_deref()
        }) {
            return true;
        }
        if kind == "workspaces" {
            self.billing.workspaces = value["workspaces"].as_array().cloned().unwrap_or_default();
        } else if kind == "credits" {
            match serde_json::from_value(value["data"].clone()) {
                Ok(balance) => self.billing.credits = Some(balance),
                Err(_) => {
                    self.billing.credit_error =
                        Some("Could not read the prepaid balance. Refresh to retry.".into())
                }
            }
        } else if kind == "credit-checkout" {
            if let Some(url) = value["data"]["checkoutUrl"]
                .as_str()
                .filter(|v| v.starts_with("https://"))
            {
                cx.open_url(url);
            } else {
                self.billing.credit_error =
                    Some("The provider returned an invalid credit checkout link.".into());
            }
        } else if kind == "entitlements" {
            self.billing.subscribed = zuse_model::cloud_billing::cloud_subscribed(
                &value["data"],
                chrono::Utc::now().timestamp_millis(),
            );
            self.billing.catalog = serde_json::from_value(value["data"]["catalog"].clone()).ok();
            if self.billing.subscribed == Some(false)
                && self.billing.error.as_deref()
                    == Some("An active cloud billing period is required.")
            {
                self.billing.error = None;
            }
            if self.billing.subscribed.is_none() {
                self.billing.error =
                    Some("Could not read the subscription. Refresh to retry.".into());
            }
        } else if kind == "limits" || kind == "limits-save" {
            self.receive_member_limits(&value["data"], kind == "limits-save", cx);
        } else if kind == "portal" {
            if value["data"]["trialConverted"] == true {
                // The trial ended and Cloud started; nothing to open.
                cx.notify();
                self.refresh_billing(false);
                return true;
            }
            if let Some(url) = value["data"]["portalUrl"]
                .as_str()
                .or_else(|| value["data"]["checkoutUrl"].as_str())
                .map(str::to_owned)
                .as_deref()
                .filter(|url| url.starts_with("https://"))
            {
                cx.open_url(url);
            } else {
                self.billing.error =
                    Some("The billing provider returned an invalid portal link.".into());
            }
        } else if matches!(kind, "summary" | "cap") {
            match serde_json::from_value::<BillingSummary>(value["data"].clone()) {
                Ok(summary) => {
                    self.billing_cap.update(cx, |input, cx| {
                        input.set_value(cap_dollars(summary.overage_cap_micros), cx)
                    });
                    self.billing.summary = Some(summary);
                    if kind == "cap" {
                        self.billing.cap_request = None;
                        self.billing.notice = Some("Monthly overage cap saved.".into());
                    }
                }
                Err(_) => {
                    self.billing.error = Some("Cloud billing returned an invalid summary.".into())
                }
            }
        } else {
            match serde_json::from_value::<BillingUsagePage>(value["data"].clone()) {
                Ok(page) => {
                    if kind == "usage" {
                        self.billing.items.clear();
                    }
                    for item in page.items {
                        if !self
                            .billing
                            .items
                            .iter()
                            .any(|old| old.entry_id == item.entry_id)
                        {
                            self.billing.items.push(item);
                        }
                    }
                    self.billing.cursor = page.next_cursor;
                }
                Err(_) => {
                    self.billing.error =
                        Some("Cloud billing returned invalid usage history.".into())
                }
            }
        }
        cx.notify();
        true
    }
    /// The Cloud computer pages (Overview, Repositories, Environments,
    /// Machine, Agent accounts): the shared setup panel, set to the page the
    /// settings section shows. Usage and Billing have their own sections.
    pub(super) fn billing_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.billing.owner.is_none() {
            return self.billing_gate(cx);
        }
        let overview = self.settings_section == crate::settings_view::Section::Cloud;
        let subscribed = self.billing.subscribed;
        let onboarding = self.repository_panel.update(cx, |panel, cx| {
            panel.set_usage(false, None, cx);
            panel.set_cloud_subscribed(subscribed, cx);
            panel.onboarding_active()
        });
        self.slack_panel.update(cx, |panel, cx| {
            panel.bind_owner(self.billing.owner.clone(), cx)
        });
        // Account/repository/environment setup is available before compute
        // entitlement. Allocation keeps its independent server-side gate.
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(self.repository_panel.clone());
        if crate::slack_settings::SHOW_SLACK_SETTINGS && overview && !onboarding {
            body = body.child(self.slack_panel.clone());
        }
        body.into_any_element()
    }
    fn billing_workspace_name(&self, cx: &App) -> Option<String> {
        let name = self.team_card.read(cx).current_name();
        (!matches!(name.as_str(), "Local workspace" | "Choose workspace")).then_some(name)
    }
    fn billing_data<'a>(
        &'a self,
        members: &'a [(String, String)],
        workspace_name: Option<&'a str>,
        cx: &App,
    ) -> crate::cloud_billing_view::Data<'a> {
        use crate::cloud_billing_view as view;
        let limits_dirty = self.billing.member_limits.as_ref().is_some_and(|limits| {
            view::default_dirty(limits, &self.billing_limit_inputs[0].read(cx).value(cx))
        });
        let pending = |kind| self.billing.requests.values().any(|(tag, _)| *tag == kind);
        let personal = self
            .billing
            .owner
            .as_ref()
            .is_some_and(|(_, org)| org.is_none());
        view::Data {
            subscribed: self.billing.subscribed,
            pending: view::Pending {
                loading: pending("summary")
                    || pending("usage")
                    || pending("more")
                    || pending("entitlements"),
                subscription: pending("portal"),
                credits: pending("credit-checkout") || pending("credits"),
                cap: pending("cap"),
                limits: pending("limits-save"),
            },
            summary: self.billing.summary.as_ref(),
            catalog: self.billing.catalog.as_ref(),
            usage: &self.billing.items,
            credits: self.billing.credits.as_ref(),
            credit_amount: self.billing.credit_amount.unwrap_or(2500),
            error: self.billing.error.as_deref(),
            credit_error: self.billing.credit_error.as_deref(),
            more: self.billing.cursor.is_some(),
            history_open: self.billing.history_open,
            workspaces: &self.billing.workspaces,
            personal,
            workspace_name,
            viewer: self
                .billing
                .owner
                .as_ref()
                .map(|(account, _)| account.as_str()),
            members,
            scope: self.billing.scope,
            split: self.billing.split,
            limits: self
                .billing
                .member_limits
                .as_ref()
                .filter(|_| !personal),
            limit_member: self.billing.limit_member.as_deref(),
            limit_menu: self.billing.limit_menu,
            limits_dirty,
            // Limits are only readable with billing access, which also
            // allows changing them.
            manage_limits: true,
        }
    }
    fn billing_action(
        &mut self,
        action: crate::cloud_billing_view::Action,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::cloud_billing_view::Action;
        use crate::settings_view::Section;
        match action {
            Action::Refresh => self.refresh_billing(false),
            Action::RefreshCredits => self.refresh_credits(false, cx),
            Action::Checkout(offer) => self.open_billing_portal(Some(offer), cx),
            Action::ManageSubscription => self.open_billing_portal(None, cx),
            Action::RaiseCap => {
                self.select_settings_section(Section::Billing, cx);
                self.billing_cap.update(cx, |input, cx| input.focus(cx));
            }
            Action::SaveCap => self.save_billing_cap(cx),
            Action::SelectCredit(amount) => self.billing.credit_amount = Some(amount),
            Action::BuyCredits => self.refresh_credits(true, cx),
            Action::MoreUsage => self.refresh_billing(true),
            Action::ToggleUsageHistory => self.billing.history_open = !self.billing.history_open,
            Action::OpenBilling => {
                self.select_settings_section(Section::Billing, cx);
                self.refresh_billing(false);
            }
            Action::OpenUsage => {
                self.select_settings_section(Section::Usage, cx);
                self.refresh_billing(false);
            }
            Action::OpenAgents => self.select_settings_section(Section::Providers, cx),
            Action::UsageScope(scope) => self.billing.scope = scope,
            Action::UsageSplit(split) => self.billing.split = split,
            Action::SaveLimits
            | Action::ResetLimits
            | Action::LimitMenu(_)
            | Action::EditMemberLimit(_)
            | Action::MemberDefault(_)
            | Action::MemberNoLimit(_) => self.limit_action(action, cx),
        }
        cx.notify();
    }
    /// Signed-out gate shared by the Cloud and Billing sections.
    fn billing_gate(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.cloud_account.is_null() && self.account_action_error.is_none() {
            return div().into_any_element();
        }
        let pending = self
            .pending
            .values()
            .any(|method| method == methods::CLOUD_ACCOUNT_SIGN_IN);
        let login = self.cloud_account["login"]["url"]
            .as_str()
            .map(str::to_owned);
        crate::cloud_settings::account_gate(
            crate::cloud_settings::sign_in_button(
                "cloud-account-sign-in",
                if pending {
                    "Signing in…"
                } else if login.is_some() {
                    "Continue sign-in"
                } else {
                    "Sign in"
                },
            )
            .when(pending, |view| view.opacity(0.6))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(url) = login.as_ref().filter(|url| url.starts_with("https://")) {
                    cx.open_url(url);
                } else if !pending {
                    this.account_card
                        .update(cx, |_, cx| cx.emit(crate::account_settings::Event::SignIn));
                }
            })),
            self.account_action_error
                .as_deref()
                .or_else(|| self.cloud_account["error"].as_str()),
            cx,
        )
        .into_any_element()
    }
    /// Settings → Billing: the plan, the pay-as-you-go cap, member limits,
    /// minutes top-ups and invoices for the active workspace.
    pub(super) fn billing_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.billing.owner.is_none() {
            return self.billing_gate(cx);
        }
        use crate::cloud_billing_view as view;
        let members = self.team_card.read(cx).members();
        let name = self.billing_workspace_name(cx);
        let data = self.billing_data(&members, name.as_deref(), cx);
        let limits = (!data.personal).then(|| {
            self.billing_limit_inputs
                .clone()
                .map(|input| input.into_any_element())
        });
        view::billing(
            &data,
            view::Inputs {
                cap: self.billing_cap.clone().into_any_element(),
                limits,
                viewport: window.viewport_size(),
            },
            &self.cloud_credit_focus,
            cx,
            Self::billing_action,
        )
        .into_any_element()
    }
    /// Settings → Usage (workspace part): the period, who used what, and the
    /// computers behind it. Empty while signed out.
    pub(super) fn workspace_usage_page(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.billing.owner.is_none() {
            return div().into_any_element();
        }
        use crate::cloud_billing_view as view;
        let members = self.team_card.read(cx).members();
        let name = self.billing_workspace_name(cx);
        let data = self.billing_data(&members, name.as_deref(), cx);
        view::compute(&data, &Default::default(), cx, Self::billing_action).into_any_element()
    }
}
