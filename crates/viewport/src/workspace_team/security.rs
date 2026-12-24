//! Security on the Workspace page, for owners and admins: the workspace's
//! domains, its identity provider, what is required of members, and the
//! audit log as a page of its own. Also what someone sees whose workspace
//! asks them to sign in through its identity provider first.
use super::style::{list_row, person, secondary, section, small_primary, text_button};
use super::*;
use crate::cloud_settings::{kit, style as cs};
use crate::onboarding::look;

/// What a request made here is for.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Read,
    Change,
    /// Checks the DNS record of the domain at this place in the list.
    Verify(usize),
    AddDomain,
    Setup,
    SignIn,
    /// A page of the log; `true` continues after the last entry shown.
    Audit(bool),
    Export,
}

/// Time ranges of the log, in days; 0 is any time.
const RANGES: [(i64, &str); 4] = [
    (7, "Last 7 days"),
    (30, "Last 30 days"),
    (90, "Last 90 days"),
    (0, "Any time"),
];
const DEFAULT_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;

struct Log {
    entries: Vec<Value>,
    next: Option<String>,
    groups: Vec<(String, String)>,
    actor: String,
    action: String,
    days: i64,
    loaded: bool,
    /// Pages of the export collected so far, and the query they all share.
    csv: String,
    export: Value,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            entries: vec![],
            next: None,
            groups: vec![],
            actor: String::new(),
            action: String::new(),
            days: DEFAULT_DAYS,
            loaded: false,
            csv: String::new(),
            export: Value::Null,
        }
    }
}

/// Requests of this section run beside the page's own, one at a time.
#[derive(Default)]
pub(super) struct Security {
    data: Value,
    error: Option<String>,
    request: Option<(u64, Ask)>,
    /// The "Add a domain" dialog is open.
    pub(super) adding: bool,
    /// The audit log is open in place of the page.
    pub(super) log_open: bool,
    log: Log,
    /// Setup or sign-in continues in the browser: read again on return.
    away: bool,
}

impl Log {
    /// Whether an empty list may be empty because of the filters.
    fn filtered(&self) -> bool {
        !self.actor.is_empty() || !self.action.is_empty() || !matches!(self.days, 0 | DEFAULT_DAYS)
    }

    fn query(&self) -> Value {
        let mut query = json!({});
        if !self.actor.is_empty() {
            query["actor"] = json!(self.actor);
        }
        if !self.action.is_empty() {
            query["action"] = json!(self.action);
        }
        if self.days > 0 {
            query["from"] = json!(chrono::Utc::now().timestamp_millis() - self.days * DAY_MS);
        }
        query
    }
}

impl Security {
    fn busy(&self) -> bool {
        matches!(self.request, Some((_, ask)) if !matches!(ask, Ask::Read | Ask::Audit(_)))
    }
    fn asking(&self, ask: Ask) -> bool {
        self.request.is_some_and(|(_, current)| current == ask)
    }
    fn verified(&self) -> Vec<&str> {
        self.data["domains"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|row| row["state"] == "verified")
            .filter_map(|row| row["domain"].as_str())
            .collect()
    }
    fn connected(&self) -> bool {
        self.data["connection"]["state"] == "active"
    }
}

/// "OktaSAML" reads "Okta (SAML)", under the connection's own name if it has
/// one. The web app's `connectionLabel` says the same.
fn connection_label(connection: &Value) -> String {
    let kind = connection["type"].as_str().unwrap_or("");
    let protocol = ["SAML", "OIDC"]
        .into_iter()
        .find(|protocol| kind.ends_with(protocol));
    let provider = match kind.strip_suffix(protocol.unwrap_or("")).unwrap_or(kind) {
        "Azure" => "Microsoft Entra ID",
        "Google" => "Google Workspace",
        "ADFS" => "AD FS",
        "" | "Generic" => "Identity provider",
        other => other,
    };
    let name = connection["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or(provider);
    match protocol {
        Some(protocol) => format!("{name} ({protocol})"),
        None => name.to_owned(),
    }
}

fn domain_status(state: &str) -> &'static str {
    match state {
        "verified" => "Verified",
        "failed" => "The record wasn't found. Check it, then verify again.",
        _ => "Waiting for the DNS record. It can take a few hours to show up.",
    }
}

/// "OK" and "why not" of requiring single sign-on.
fn require_blocked(security: &Security) -> Option<&'static str> {
    if security.data["required"] == true {
        None
    } else if security.verified().is_empty() {
        Some("Needs a verified domain and an active identity provider.")
    } else if !security.connected() {
        Some("Needs an active identity provider.")
    } else {
        None
    }
}

/// What the requirement's row says. `refused`: this owner's own session
/// doesn't meet it.
fn require_status(security: &Security, refused: bool) -> &'static str {
    match require_blocked(security) {
        Some(blocked) => blocked,
        None if security.data["required"] != true => {
            "Members on your domains must sign in through your identity provider."
        }
        None if refused => {
            "You're not signed in with single sign-on, so cloud chats stay closed for you. Continue with single sign-on to open them."
        }
        None => {
            "Members on your domains sign in through your identity provider. Owners can always open these settings."
        }
    }
}

fn actor_name(entry: &Value) -> String {
    entry["actorName"]
        .as_str()
        .filter(|name| !name.is_empty() && *name != "Member")
        .or(entry["actorEmail"].as_str())
        .unwrap_or(
            if entry["actorId"].as_str().is_some_and(|id| !id.is_empty()) {
                "Former member"
            } else {
                "Automatic"
            },
        )
        .to_owned()
}

fn when(entry: &Value) -> String {
    entry["createdAt"]
        .as_i64()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%b %-d, %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn small(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .line_height(px(17.))
        .text_color(look::muted())
        .child(text.into())
}

/// Dims a button that does nothing right now.
fn quiet_unless(enabled: bool, button: Stateful<Div>) -> Stateful<Div> {
    button.when(!enabled, |button| {
        button.tab_index(-1).opacity(0.45).cursor_default()
    })
}

/// The switch at the end of a row; it does nothing while `enabled` is false.
fn switch(id: &'static str, label: &'static str, on: bool, enabled: bool) -> Stateful<Div> {
    s::toggle(id, on, label)
        .tab_index(if enabled { 0 } else { -1 })
        .when(!enabled, |toggle| toggle.opacity(0.45).cursor_default())
}

impl TeamCard {
    fn may_secure(&self) -> bool {
        matches!(self.role(), Some("owner" | "admin")) && self.selected_org().is_some()
    }

    /// The workspace is open, but this session may not use it: its admins
    /// require single sign-on. Owners keep the page, to be able to fix it.
    pub(super) fn sso_blocked(&self) -> bool {
        self.sso_refused(|role| role != "owner")
    }

    /// This session doesn't meet the open workspace's requirement, for
    /// someone whose role there is one of `roles`.
    fn sso_refused(&self, roles: fn(&str) -> bool) -> bool {
        self.selected_org().is_some_and(|selected| {
            self.workspaces.iter().any(|row| {
                row["id"] == selected
                    && row["ssoRequired"] == true
                    && roles(row["role"].as_str().unwrap_or(""))
            })
        })
    }

    fn ask(&mut self, ask: Ask, method: &'static str, mut params: Value, cx: &mut Context<Self>) {
        if self.security.busy() {
            return;
        }
        let Some((account, org)) = &self.owner else {
            return;
        };
        // Signing in belongs to the account, not to the open workspace.
        if ask != Ask::SignIn {
            params["expectedAccountId"] = json!(account);
            params["expectedOrganizationId"] = json!(org);
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.security.request = Some((self.sequence, ask));
        if ask != Ask::Read {
            self.security.error = None;
        }
        cx.emit(Request {
            id: self.sequence,
            method,
            params,
        });
        cx.notify();
    }

    /// Reads the settings once the page knows this person manages them.
    pub(super) fn load_security(&mut self, again: bool, cx: &mut Context<Self>) {
        if self.may_secure()
            && self.security.request.is_none()
            && (again || self.security.data.is_null())
        {
            self.ask(Ask::Read, methods::CLOUD_WORKSPACE_SECURITY, json!({}), cx);
        }
    }

    /// Back from the browser, where setup or sign-in continued. Whether the
    /// page should be read again now.
    pub(super) fn security_returned(&mut self, cx: &mut Context<Self>) -> bool {
        let away = std::mem::take(&mut self.security.away);
        if away {
            self.load_security(true, cx);
        }
        away
    }

    /// Takes a reply that belongs to this section. False for any other.
    pub(super) fn receive_security(
        &mut self,
        id: u64,
        result: &Result<Value, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((_, ask)) = self
            .security
            .request
            .filter(|(expected, _)| *expected == id)
        else {
            return false;
        };
        self.security.request = None;
        cx.notify();
        let value = match result {
            Ok(value) => value,
            Err(error) => {
                self.security.log.csv.clear();
                self.security.error = Some(friendly(error));
                // Someone else changed them first: show what is saved.
                if ask == Ask::Change {
                    self.load_security(true, cx);
                }
                return true;
            }
        };
        if ask == Ask::SignIn {
            match crate::onboarding::sign_in_url(value) {
                Some(url) => {
                    self.security.away = true;
                    cx.open_url(url);
                }
                None => {
                    self.security.error = Some("Couldn't start single sign-on. Try again.".into());
                }
            }
            return true;
        }
        let ours = self.owner.as_ref().is_some_and(|(account, org)| {
            value["accountId"] == *account && value["organizationId"] == json!(org)
        });
        if !ours {
            self.security.error = Some("Your workspace changed. Refresh to continue.".into());
            return true;
        }
        let data = &value["data"];
        match ask {
            Ask::Read | Ask::Change | Ask::Verify(_) | Ask::AddDomain => {
                if self.security.data.is_null() {
                    // The first read had failed.
                    self.security.error = None;
                }
                if ask == Ask::AddDomain {
                    self.security.adding = false;
                }
                self.keep_security(data);
            }
            Ask::Setup => match data["url"]
                .as_str()
                .filter(|url| url.starts_with("https://"))
            {
                Some(url) => {
                    self.security.away = true;
                    cx.open_url(url);
                }
                None => self.security.error = Some("Couldn't open setup. Try again.".into()),
            },
            Ask::Audit(more) => {
                let log = &mut self.security.log;
                if !more {
                    log.entries.clear();
                }
                log.entries
                    .extend(data["events"].as_array().cloned().unwrap_or_default());
                log.next = data["nextCursor"].as_str().map(str::to_owned);
                log.loaded = true;
                log.groups = data["groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|group| {
                        Some((
                            group["id"].as_str()?.to_owned(),
                            group["label"].as_str()?.to_owned(),
                        ))
                    })
                    .collect();
            }
            Ask::Export => {
                self.security
                    .log
                    .csv
                    .push_str(data["csv"].as_str().unwrap_or(""));
                match data["nextCursor"].as_str() {
                    Some(before) => self.export_page(Some(before), cx),
                    None => self.save_export(cx),
                }
            }
            Ask::SignIn => {}
        }
        true
    }

    /// Every change answers with the settings as saved.
    pub(super) fn keep_security(&mut self, data: &Value) {
        if data["domains"].is_array() {
            self.security.data = data.clone();
        }
    }

    fn save_security(&mut self, change: Value, cx: &mut Context<Self>) {
        let body = self.security_body(change);
        self.ask(
            Ask::Change,
            methods::CLOUD_WORKSPACE_SECURITY_UPDATE,
            body,
            cx,
        );
    }

    fn security_body(&self, change: Value) -> Value {
        let now = &self.security.data;
        let mut body = json!({
            "required": now["required"] == true,
            "autoJoin": now["autoJoin"] == true,
            "defaultRole": now["defaultRole"].as_str().unwrap_or("member"),
            "expectedRevision": now["revision"].as_i64().unwrap_or(0),
        });
        for (key, value) in change.as_object().into_iter().flatten() {
            body[key] = value.clone();
        }
        body
    }

    fn sign_in_with_sso(&mut self, cx: &mut Context<Self>) {
        let Some(org) = self.selected_org().map(str::to_owned) else {
            return;
        };
        self.ask(
            Ask::SignIn,
            methods::CLOUD_ACCOUNT_SIGN_IN,
            json!({"browser": true, "organizationId": org}),
            cx,
        );
    }

    fn open_add_domain(&mut self, cx: &mut Context<Self>) {
        self.security.adding = true;
        self.security.error = None;
        self.domain.update(cx, |input, cx| {
            input.set_value(String::new(), cx);
            input.focus(cx);
        });
        cx.notify();
    }

    fn close_add_domain(&mut self, cx: &mut Context<Self>) {
        self.security.adding = false;
        self.security.error = None;
        cx.notify();
    }

    pub(super) fn add_domain(&mut self, cx: &mut Context<Self>) {
        let domain = self.domain.read(cx).value(cx).trim().to_owned();
        if self.security.adding && !domain.is_empty() {
            self.ask(
                Ask::AddDomain,
                methods::CLOUD_WORKSPACE_DOMAIN_ADD,
                json!({"domain": domain}),
                cx,
            );
        }
    }

    /// Turning the requirement on can shut people out, so the dialog says
    /// who, and what still works.
    pub(super) fn ask_require(&mut self, cx: &mut Context<Self>) {
        let domains = self.security.verified().join(" or ");
        let mut details = vec![
            format!("Everyone with an address on {domains} must sign in through your identity provider. Until they do, they can't open this workspace."),
            "People on other domains keep signing in as they do now.".into(),
            "Owners can always open workspace settings, so you can turn this off if your identity provider breaks.".into(),
            "Chats and agents on members' own computers keep working.".into(),
        ];
        if self.security.data["signedInWithSso"] != true {
            details.push(
                "To check first that it works, cancel and choose Continue with single sign-on."
                    .into(),
            );
        }
        self.dialog_surface = Surface::Page;
        self.confirmation = Some(Confirmation {
            title: "Require single sign-on?".into(),
            message: "Members have to sign in again before they can go on.".into(),
            details,
            action: "Require single sign-on".into(),
            destructive: false,
            type_to_confirm: None,
            success: "Single sign-on is required now.".into(),
            method: methods::CLOUD_WORKSPACE_SECURITY_UPDATE,
            body: self.security_body(json!({"required": true})),
            loading: false,
        });
        cx.notify();
    }

    fn ask_remove_domain(&mut self, id: String, domain: String, cx: &mut Context<Self>) {
        let last =
            self.security.data["required"] == true && self.security.verified() == [domain.as_str()];
        self.dialog_surface = Surface::Page;
        self.confirmation = Some(Confirmation {
            title: format!("Remove {domain}?"),
            message: if last {
                "It's the only verified domain, so single sign-on stops being required and members can sign in any way."
            } else {
                "Single sign-on no longer applies to addresses on it. Members stay in the workspace."
            }
            .into(),
            details: vec![],
            action: "Remove domain".into(),
            destructive: true,
            type_to_confirm: None,
            success: format!("{domain} was removed."),
            method: methods::CLOUD_WORKSPACE_DOMAIN_REMOVE,
            body: json!({"domainId": id}),
            loading: false,
        });
        cx.notify();
    }

    /// The Security section, or `None` for anyone who doesn't manage it.
    pub(super) fn security_section(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.may_secure() {
            return None;
        }
        let security = &self.security;
        if security.data.is_null() && security.error.is_none() {
            // Nothing until the first answer, so rows never appear above ones
            // already there.
            return None;
        }
        let free = !security.busy() && self.pending.is_none();
        let mut rows: Vec<AnyElement> = vec![];
        if security.data.is_object() {
            rows.push(
                look::wrapping_row(
                    true,
                    "Domains",
                    "Prove your company owns its email domain. Single sign-on applies to addresses on it.",
                    Some(
                        quiet_unless(free, secondary("workspace-domain-add", "Add domain"))
                            .when(free, |button| {
                                button.on_click(
                                    cx.listener(|this, _, _, cx| this.open_add_domain(cx)),
                                )
                            })
                            .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
            let domains = security.data["domains"].as_array().into_iter().flatten();
            for (index, row) in domains.enumerate() {
                rows.push(self.domain_row(index, row, free, cx));
            }
            rows.push(self.provider_row(free, cx));
            let required = security.data["required"] == true;
            let enabled = free && require_blocked(security).is_none();
            rows.push(
                look::wrapping_row(
                    false,
                    "Require single sign-on",
                    require_status(security, self.sso_refused(|_| true)),
                    Some(
                        switch(
                            "workspace-sso-required",
                            "Require single sign-on",
                            required,
                            enabled,
                        )
                        .when(enabled, |toggle| {
                            toggle.on_click(cx.listener(move |this, _, _, cx| {
                                if required {
                                    this.save_security(json!({"required": false}), cx)
                                } else {
                                    this.ask_require(cx)
                                }
                            }))
                        })
                        .into_any_element(),
                    ),
                )
                .into_any_element(),
            );
            rows.push(self.join_row(free, cx));
            if security.data["autoJoin"] == true {
                rows.push(self.join_role_row(free, cx));
            }
        }
        rows.push(
            list_row(
                rows.is_empty(),
                None,
                "Audit log",
                "Who signed in and what they changed, kept for a year.",
                Some(
                    secondary("workspace-audit-open", "View")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.security.log_open = true;
                            this.security.error = None;
                            this.load_log(false, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
        );
        if let Some(error) = &security.error
            && !security.adding
        {
            rows.push(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(look::hairline())
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(look::error(error.clone()))
                    .when(security.data.is_null(), |row| {
                        row.child(
                            text_button("workspace-security-retry", "Try again").on_click(
                                cx.listener(|this, _, _, cx| this.load_security(true, cx)),
                            ),
                        )
                    })
                    .into_any_element(),
            );
        }
        Some(section("Security", None, look::card(rows)))
    }

    fn domain_row(
        &self,
        index: usize,
        row: &Value,
        free: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row["id"].as_str().unwrap_or_default().to_owned();
        let domain = row["domain"].as_str().unwrap_or_default().to_owned();
        let verified = row["state"] == "verified";
        let mut controls = div().flex_none().flex().items_center().gap(px(8.));
        if !verified {
            let id = id.clone();
            let label = if self.security.asking(Ask::Verify(index)) {
                "Verifying…"
            } else {
                "Verify"
            };
            controls = controls.child(
                quiet_unless(free, secondary(("workspace-domain-verify", index), label)).when(
                    free,
                    |button| {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.ask(
                                Ask::Verify(index),
                                methods::CLOUD_WORKSPACE_DOMAIN_VERIFY,
                                json!({"domainId": id}),
                                cx,
                            )
                        }))
                    },
                ),
            );
        }
        let name = domain.clone();
        controls = controls.child(
            quiet_unless(
                free,
                text_button(("workspace-domain-remove", index), "Remove…"),
            )
            .when(free, |button| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.ask_remove_domain(id.clone(), name.clone(), cx)
                }))
            }),
        );
        let mut out = div().w_full().child(look::wrapping_row(
            false,
            domain,
            domain_status(row["state"].as_str().unwrap_or("")),
            Some(controls.into_any_element()),
        ));
        let record = &row["record"];
        if !verified && record.is_object() {
            let mut lines = div()
                .mx(px(14.))
                .mb(px(12.))
                .px(px(12.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(look::RADIUS))
                .bg(s::frame_bg());
            for (line, (label, key)) in [("Type", "type"), ("Name", "name"), ("Value", "value")]
                .into_iter()
                .enumerate()
            {
                let text = record[key].as_str().unwrap_or_default().to_owned();
                let copied = text.clone();
                lines = lines.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(small(label).w(px(44.)).flex_none())
                        .child(small(text).flex_1().min_w_0().text_color(look::text()))
                        .when(key != "type", |row| {
                            row.child(
                                cs::icon_button(
                                    SharedString::from(format!(
                                        "workspace-domain-copy-{index}-{line}"
                                    )),
                                    "copy",
                                    if key == "name" {
                                        "Copy name"
                                    } else {
                                        "Copy value"
                                    },
                                    false,
                                    false,
                                )
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                                }),
                            )
                        }),
                );
            }
            out = out.child(lines);
        }
        out.into_any_element()
    }

    fn provider_row(&self, free: bool, cx: &mut Context<Self>) -> AnyElement {
        let security = &self.security;
        let connection = &security.data["connection"];
        let verified = !security.verified().is_empty();
        let status = if connection.is_null() {
            if verified {
                "Not set up yet. Setup opens in your browser.".to_owned()
            } else {
                "Verify a domain first, then connect Okta, Microsoft Entra ID, Google Workspace or another provider.".to_owned()
            }
        } else {
            format!(
                "{} · {}",
                connection_label(connection),
                match connection["state"].as_str() {
                    Some("active") => "Active",
                    Some("inactive") => "Turned off",
                    _ => "Setup isn't finished",
                }
            )
        };
        let enabled = free && (verified || !connection.is_null());
        let label = if security.asking(Ask::Setup) {
            "Opening…"
        } else if connection.is_null() {
            "Configure"
        } else {
            "Manage"
        };
        let controls = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .when(
                security.connected() && security.data["signedInWithSso"] != true,
                |row| {
                    let label = if security.asking(Ask::SignIn) {
                        "Opening your browser…"
                    } else {
                        "Continue with single sign-on"
                    };
                    row.child(
                        quiet_unless(free, secondary("workspace-sso-continue", label)).when(
                            free,
                            |button| {
                                button.on_click(
                                    cx.listener(|this, _, _, cx| this.sign_in_with_sso(cx)),
                                )
                            },
                        ),
                    )
                },
            )
            .child(
                quiet_unless(enabled, secondary("workspace-sso-setup", label)).when(
                    enabled,
                    |button| {
                        button.on_click(cx.listener(|this, _, _, cx| {
                            this.ask(
                                Ask::Setup,
                                methods::CLOUD_WORKSPACE_SSO_SETUP,
                                json!({}),
                                cx,
                            )
                        }))
                    },
                ),
            );
        look::wrapping_row(
            false,
            "Identity provider",
            status,
            Some(controls.into_any_element()),
        )
        .into_any_element()
    }

    fn join_row(&self, free: bool, cx: &mut Context<Self>) -> AnyElement {
        let security = &self.security;
        let on = security.data["autoJoin"] == true;
        let possible = on || !security.verified().is_empty();
        let enabled = free && possible;
        let toggle = switch(
            "workspace-sso-join",
            "Let people on your domains join",
            on,
            enabled,
        )
        .when(enabled, |toggle| {
            toggle.on_click(
                cx.listener(move |this, _, _, cx| this.save_security(json!({"autoJoin": !on}), cx)),
            )
        });
        look::wrapping_row(
            false,
            "Let people on your domains join",
            if possible {
                "Someone new becomes a member the first time they use single sign-on, without an invitation."
            } else {
                "Needs a verified domain."
            },
            Some(toggle.into_any_element()),
        )
        .into_any_element()
    }

    fn join_role_row(&self, free: bool, cx: &mut Context<Self>) -> AnyElement {
        let role = match self.security.data["defaultRole"].as_str() {
            Some("developer") => "Developer",
            _ => "Member",
        };
        let picker = self.picker(
            "workspace-join-role",
            role.to_owned(),
            vec![
                ("member".into(), "Member".into()),
                ("developer".into(), "Developer".into()),
            ],
            free,
            |this, value, cx| this.save_security(json!({"defaultRole": value}), cx),
            cx,
        );
        look::wrapping_row(
            false,
            "New people join as",
            "You can change anyone's role later under Members.",
            Some(picker),
        )
        .into_any_element()
    }

    /// A select whose choices are `(value, label)`.
    fn picker(
        &self,
        id: &'static str,
        current: String,
        choices: Vec<(String, String)>,
        enabled: bool,
        choose: fn(&mut Self, String, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = enabled && self.menu.as_deref() == Some(id);
        let mut select = div().relative().flex_none().child(
            kit::select_trigger(id, current.clone(), open)
                .h(px(30.))
                .text_size(px(13.))
                .when(!enabled, |select| select.opacity(0.45).cursor_default())
                .when(enabled, |select| {
                    select.on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_menu(id.to_owned(), cx)),
                    )
                }),
        );
        if open {
            let mut menu = kit::menu_surface()
                .id(SharedString::from(format!("{id}-menu")))
                .role(Role::Menu)
                .w(px(220.))
                .max_h(px(320.))
                .overflow_y_scroll();
            for (index, (value, label)) in choices.into_iter().enumerate() {
                let selected = label == current;
                menu = menu.child(
                    kit::select_option(
                        SharedString::from(format!("{id}-{index}")),
                        label,
                        "",
                        selected,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        choose(this, value.clone(), cx);
                        cx.notify();
                    })),
                );
            }
            let menu = self.close_menu_on_outside(menu, cx);
            select = select.child(super::view::drop_down(menu));
        }
        select.into_any_element()
    }

    // The audit log.

    fn load_log(&mut self, more: bool, cx: &mut Context<Self>) {
        let mut query = self.security.log.query();
        query["limit"] = json!(50);
        if more {
            let Some(before) = self.security.log.next.clone() else {
                return;
            };
            query["before"] = json!(before);
        }
        self.ask(Ask::Audit(more), methods::CLOUD_WORKSPACE_AUDIT, query, cx);
    }

    fn start_export(&mut self, cx: &mut Context<Self>) {
        let log = &mut self.security.log;
        log.csv.clear();
        // Every page answers the same question, whatever is chosen meanwhile.
        log.export = log.query();
        self.export_page(None, cx)
    }

    fn export_page(&mut self, before: Option<&str>, cx: &mut Context<Self>) {
        let mut query = self.security.log.export.clone();
        if let Some(before) = before {
            query["before"] = json!(before);
        }
        self.ask(
            Ask::Export,
            methods::CLOUD_WORKSPACE_AUDIT_EXPORT,
            query,
            cx,
        );
    }

    /// Asks where to put the finished export and writes it.
    fn save_export(&mut self, cx: &mut Context<Self>) {
        let csv = std::mem::take(&mut self.security.log.csv);
        let slug = self
            .current_name()
            .to_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let name = format!(
            "{}-audit-log-{}.csv",
            if slug.is_empty() { "workspace" } else { &slug },
            chrono::Local::now().format("%Y-%m-%d")
        );
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .unwrap_or_default();
        let downloads = home.join("Downloads");
        let folder = if downloads.is_dir() { downloads } else { home };
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let saved = match chosen.await {
                Ok(Ok(Some(path))) => {
                    cx.background_executor()
                        .spawn(async move { std::fs::write(path, csv).map_err(|e| e.to_string()) })
                        .await
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => Err(error.to_string()),
            };
            let _ = this.update(cx, |this, cx| {
                match saved {
                    Ok(()) => this.flash("Audit log exported.", cx),
                    Err(error) => {
                        this.security.error = Some(format!("Couldn't save the export: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The audit log, in place of the page.
    pub(super) fn log_page(&self, cx: &mut Context<Self>) -> Div {
        let log = &self.security.log;
        let people: Vec<(String, String)> = std::iter::once((String::new(), "Everyone".into()))
            .chain(
                self.data["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|member| {
                        Some((
                            member["userId"].as_str()?.to_owned(),
                            super::view::member_name(member),
                        ))
                    }),
            )
            .collect();
        let groups: Vec<(String, String)> =
            std::iter::once((String::new(), "All activity".to_owned()))
                .chain(log.groups.iter().cloned())
                .collect();
        let chosen = |choices: &[(String, String)], value: &str| {
            choices
                .iter()
                .find(|(id, _)| id == value)
                .or(choices.first())
                .map(|(_, label)| label.clone())
                .unwrap_or_default()
        };
        let person_label = chosen(&people, &log.actor);
        let group_label = chosen(&groups, &log.action);
        let range = RANGES
            .iter()
            .find(|(days, _)| *days == log.days)
            .map_or("Any time", |(_, label)| *label);
        let free = !self.security.busy();
        let ready = free && !log.entries.is_empty();
        let export = secondary(
            "workspace-audit-export",
            if self.security.asking(Ask::Export) {
                "Exporting…"
            } else {
                "Export CSV"
            },
        );
        let export = quiet_unless(ready, export).when(ready, |button| {
            button.on_click(cx.listener(|this, _, _, cx| this.start_export(cx)))
        });
        let filters = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.picker(
                "workspace-audit-person",
                person_label,
                people,
                free,
                |this, value, cx| {
                    this.security.log.actor = value;
                    this.load_log(false, cx)
                },
                cx,
            ))
            .child(self.picker(
                "workspace-audit-activity",
                group_label,
                groups,
                free,
                |this, value, cx| {
                    this.security.log.action = value;
                    this.load_log(false, cx)
                },
                cx,
            ))
            .child(
                self.picker(
                    "workspace-audit-range",
                    range.to_owned(),
                    RANGES
                        .iter()
                        .map(|(days, label)| (days.to_string(), (*label).to_owned()))
                        .collect(),
                    free,
                    |this, value, cx| {
                        this.security.log.days = value.parse().unwrap_or(0);
                        this.load_log(false, cx)
                    },
                    cx,
                ),
            );
        let mut rows: Vec<AnyElement> = log
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let name = actor_name(entry);
                let origin = [entry["ip"].as_str(), entry["client"].as_str()]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · ");
                let seed = entry["actorId"].as_str().unwrap_or("system");
                list_row(
                    index == 0,
                    Some(person(seed, &name, 32.).into_any_element()),
                    name.clone(),
                    entry["summary"].as_str().unwrap_or_default().to_owned(),
                    Some(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(small(when(entry)).text_color(look::text()))
                            .when(!origin.is_empty(), |v| {
                                v.child(small(origin).max_w(px(200.)).truncate())
                            })
                            .into_any_element(),
                    ),
                )
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            let text = if !log.loaded || matches!(self.security.request, Some((_, Ask::Audit(_)))) {
                "Reading the latest entries…"
            } else if log.filtered() {
                "Nothing matches. Choose other filters to see more."
            } else {
                "Nothing recorded yet. Sign-ins and changes to this workspace show up here."
            };
            rows.push(
                div()
                    .px(px(14.))
                    .py(px(24.))
                    .flex()
                    .justify_center()
                    .child(look::note(text))
                    .into_any_element(),
            );
        }
        if log.next.is_some() {
            rows.push(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(look::hairline())
                    .flex()
                    .justify_center()
                    .child(
                        secondary("workspace-audit-more", "Load older")
                            .on_click(cx.listener(|this, _, _, cx| this.load_log(true, cx))),
                    )
                    .into_any_element(),
            );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(self.log_breadcrumb(cx))
            .child(section(
                "Audit log",
                Some(export.into_any_element()),
                look::note("Who signed in and what they changed. Entries are kept for a year."),
            ))
            .when_some(self.security.error.clone(), |page, error| {
                page.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(look::error(error))
                        .child(
                            text_button("workspace-audit-retry", "Try again")
                                .on_click(cx.listener(|this, _, _, cx| this.load_log(false, cx))),
                        ),
                )
            })
            .child(filters)
            .child(look::card(rows))
    }

    /// "‹ Workspace / Audit log", as on a plugin's page.
    fn log_breadcrumb(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(28.))
            .text_size(px(13.))
            .child(
                div()
                    .id("workspace-audit-back")
                    .role(Role::Button)
                    .aria_label("Back to workspace settings")
                    .tab_index(0)
                    .h(px(28.))
                    .ml(px(-6.))
                    .pl(px(4.))
                    .pr(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(look::muted())
                    .hover(|v| v.bg(s::frame_bg()).text_color(look::text()))
                    .child(
                        crate::assets::icon("alt-arrow-left")
                            .size(px(14.))
                            .text_color(look::muted()),
                    )
                    .child("Workspace")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.security.log_open = false;
                        this.security.error = None;
                        this.menu = None;
                        this.load_security(false, cx);
                        cx.notify();
                    })),
            )
            .child(div().text_color(look::muted().opacity(0.4)).child("/"))
            .child(div().text_color(look::text()).child("Audit log"))
    }

    /// In place of the page for someone who has to use single sign-on first.
    pub(super) fn sso_required_page(&self, cx: &mut Context<Self>) -> Div {
        let starting = self.security.asking(Ask::SignIn);
        let signed_in = self
            .account_email
            .as_ref()
            .map(|email| format!(" You're signed in as {email}."))
            .unwrap_or_default();
        let body = format!(
            "Sign in with your company's identity provider to open its cloud chats and settings.{signed_in} Chats on this computer keep working."
        );
        let page = self.whole_page(
            super::style::avatar(
                self.selected_id().unwrap_or("local"),
                &self.current_name(),
                44.,
            )
            .into_any_element(),
            &format!("{} requires single sign-on", self.current_name()),
            &body,
            Some(
                small_primary(
                    "workspace-sso-continue",
                    if starting {
                        "Opening your browser…"
                    } else {
                        "Continue with single sign-on"
                    },
                    !starting,
                )
                .h(px(34.))
                .on_click(cx.listener(|this, _, _, cx| this.sign_in_with_sso(cx)))
                .into_any_element(),
            ),
        );
        page.when_some(self.security.error.clone(), |page, error| {
            page.child(div().px(px(14.)).pb(px(14.)).child(look::error(error)))
        })
    }

    pub(super) fn domain_dialog(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let saving = self.security.asking(Ask::AddDomain);
        let enabled = !saving && !self.domain.read(cx).value(cx).trim().is_empty();
        let card = look::dialog_card(460.)
            .id("workspace-domain-dialog")
            .role(Role::Dialog)
            .aria_label("Add a domain")
            .p(px(24.))
            .gap(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_add_domain(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .child(super::dialogs::heading(
                        "Add a domain",
                        "You'll get a DNS record to add where the domain is managed.",
                    ))
                    .child(
                        look::close_button("workspace-domain-close")
                            .on_click(cx.listener(|this, _, _, cx| this.close_add_domain(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look::text())
                            .child("Domain"),
                    )
                    .child(look::field().child(div().flex_1().min_w_0().child(self.domain.clone())))
                    .child(look::note(
                        "The part after @ in your company's addresses. Add each subdomain you use for email separately.",
                    )),
            )
            .when_some(self.security.error.clone(), |card, error| {
                card.child(look::error(error))
            })
            .child(
                super::dialogs::footer()
                    .child(
                        text_button("workspace-domain-cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.close_add_domain(cx))),
                    )
                    .child(
                        small_primary(
                            "workspace-domain-confirm",
                            if saving { "Adding…" } else { "Add domain" },
                            enabled,
                        )
                        .h(px(34.))
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| this.add_domain(cx)))
                        }),
                    ),
            );
        look::dialog("workspace-domain-scrim", window.viewport_size(), card)
    }
}

#[cfg(test)]
impl TeamCard {
    pub(super) fn security_failed(&self) -> bool {
        self.security.error.is_some()
    }
    pub(super) fn filter_log_by(&mut self, actor: &str) {
        self.security.log.actor = actor.into();
    }
    pub(super) fn export_log_of(&mut self, actor: &str, cx: &mut Context<Self>) {
        self.filter_log_by(actor);
        self.start_export(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_DAYS, Log, Security, connection_label, require_status};
    use serde_json::json;

    #[test]
    fn a_connection_reads_as_people_know_its_provider() {
        for (name, kind, label) in [
            ("Acme Okta", "OktaSAML", "Acme Okta (SAML)"),
            ("", "OktaSAML", "Okta (SAML)"),
            ("", "AzureSAML", "Microsoft Entra ID (SAML)"),
            ("", "ADFSSAML", "AD FS (SAML)"),
            ("", "GenericOIDC", "Identity provider (OIDC)"),
            ("", "", "Identity provider"),
        ] {
            assert_eq!(
                connection_label(&json!({"name": name, "type": kind})),
                label
            );
        }
    }

    #[test]
    fn the_first_look_at_an_empty_log_is_not_a_filters_doing() {
        let mut log = Log::default();
        assert!(!log.filtered());
        assert!(log.query()["from"].is_i64());
        log.days = 0;
        assert!(!log.filtered());
        assert_eq!(log.query(), json!({}));
        log.days = 7;
        assert!(log.filtered());
        log.days = DEFAULT_DAYS;
        log.actor = "ada".into();
        assert!(log.filtered());
    }

    #[test]
    fn the_requirement_says_what_it_means_for_the_person_reading_it() {
        let mut security = Security {
            data: json!({"required": true, "domains": [{"domain": "acme.example", "state": "verified"}]}),
            ..Default::default()
        };
        assert!(require_status(&security, false).contains("Owners can always open"));
        assert!(require_status(&security, true).contains("cloud chats stay closed"));
        security.data["required"] = json!(false);
        assert_eq!(
            require_status(&security, false),
            "Needs an active identity provider."
        );
    }
}
