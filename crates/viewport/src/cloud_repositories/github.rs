//! One pending GitHub transaction, shared by native and browser settings.
use super::*;
impl RepositoryPanel {
    pub(super) fn github_started(&mut self, data: Value, cx: &mut Context<Self>) {
        let url = data["url"]
            .as_str()
            .filter(|url| url.starts_with("https://"))
            .map(with_return_port);
        if let Some(id) = data["operationId"].as_str() {
            self.github_operation = Some(
                json!({"operationId":id,"state":"authorizing","expiresAt":data["expiresAt"],"url":url}),
            );
            self.schedule_github_poll(cx);
        }
        if let Some(url) = url {
            cx.open_url(&url);
            self.notice = Some(
                if self.github_operation.is_some() {
                    "Finish signing in with GitHub in your browser. Zuse will continue here."
                } else {
                    "Finish connecting GitHub in your browser. Zuse will continue here."
                }
                .into(),
            );
        } else {
            self.error =
                Some("GitHub returned an invalid connection link. Refresh and try again.".into());
        }
    }
    pub(super) fn github_status(&mut self, data: Value, cx: &mut Context<Self>) {
        if self
            .github_operation
            .as_ref()
            .and_then(|op| op["operationId"].as_str())
            != data["operationId"].as_str()
        {
            return;
        }
        if data["state"] == "complete" {
            self.github_operation = None;
            self.github_poll = None;
            self.refresh(cx);
            return;
        }
        // Keep the sign-in link it opened, so it can be opened again.
        let mut data = data;
        if let Some(url) = self.github_operation.as_ref().map(|op| op["url"].clone())
            && let Some(fields) = data.as_object_mut()
        {
            fields.entry("url").or_insert(url);
        }
        self.github_operation = Some(data);
        self.schedule_github_poll(cx);
    }
    pub(super) fn github_action(
        &mut self,
        kind: &'static str,
        action: &str,
        installation: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self
            .github_operation
            .as_ref()
            .and_then(|op| op["operationId"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        if self.pending.values().any(|p| p.kind == kind) {
            return;
        }
        self.error = None;
        self.call(
            kind,
            methods::CLOUD_GITHUB_INSTALL,
            json!({"action":action,"operationId":id,"installationId":installation}),
            cx,
        );
        cx.notify();
    }
    /// Sends the code the OAuth browser displayed. Only this app's session can
    /// finish linking a GitHub identity that a browser signed in to.
    fn github_confirm(&mut self, cx: &mut Context<Self>) {
        let code = self.github_code.read(cx).value(cx).trim().to_owned();
        self.github_submit_code(code, cx);
    }
    fn github_submit_code(&mut self, code: String, cx: &mut Context<Self>) {
        let Some(id) = self
            .github_operation
            .as_ref()
            .and_then(|op| op["operationId"].as_str())
            .map(str::to_owned)
        else {
            return;
        };
        if self.pending.values().any(|p| p.kind == "github-confirm") {
            return;
        }
        if code.is_empty() {
            self.error = Some("Enter the code shown in your browser.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.call(
            "github-confirm",
            methods::CLOUD_GITHUB_INSTALL,
            json!({"action":"confirm","operationId":id,"confirmationCode":code}),
            cx,
        );
        cx.notify();
    }
    /// Submits the code the OAuth browser handed back through
    /// `zuse://github/confirm`. Only the operation this panel started, for
    /// the bound account, and is still waiting on is confirmed. Any other id,
    /// such as a connect link someone else started, is ignored: that is what
    /// keeps the code from linking a stranger's GitHub account. Returns
    /// whether the code was submitted.
    pub fn confirm_github_from_link(
        &mut self,
        operation_id: &str,
        code: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(operation) = &self.github_operation else {
            return false;
        };
        if operation_id.is_empty() || operation["operationId"].as_str() != Some(operation_id) {
            return false;
        }
        if matches!(
            operation["state"].as_str(),
            Some("expired" | "cancelled" | "failed" | "complete")
        ) {
            return false;
        }
        if self.pending.values().any(|p| p.kind == "github-confirm") {
            return false;
        }
        self.github_poll = None;
        self.github_submit_code(code.to_owned(), cx);
        self.pending.values().any(|p| p.kind == "github-confirm")
    }
    fn schedule_github_poll(&mut self, cx: &mut Context<Self>) {
        if self.account_feed_live {
            return;
        }
        if self.github_poll.is_some() || self.pending.values().any(|p| p.kind == "github-status") {
            return;
        }
        let Some(operation) = &self.github_operation else {
            return;
        };
        if !matches!(
            operation["state"].as_str(),
            Some("created" | "authorizing" | "exchanging" | "choosing" | "confirming")
        ) {
            return;
        }
        if operation["expiresAt"]
            .as_i64()
            .is_none_or(|expiry| expiry <= chrono::Utc::now().timestamp_millis())
        {
            if let Some(operation) = &mut self.github_operation {
                operation["state"] = json!("expired");
            }
            return;
        }
        self.github_poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.github_poll = None;
                this.github_action("github-status", "status", None, cx);
            });
        }));
    }
    /// The low-key GitHub actions behind "…": disconnecting your own
    /// authorization (members never change another member's account).
    pub(super) fn github_menu_items(&self) -> Vec<super::presentation::MenuItem> {
        if !self.github_native || self.github_connection_state != "connected" {
            return vec![];
        }
        vec![super::presentation::MenuItem {
            id: "ask-github-disconnect".into(),
            glyph: "logout-2",
            label: "Disconnect GitHub…".into(),
            danger: true,
            run: std::rc::Rc::new(|this: &mut Self, _: &mut Window, _: &mut Context<Self>| {
                this.github_disconnect_confirm = true;
            }),
        }]
    }

    /// Confirms a disconnect chosen from the menu.
    pub(super) fn github_disconnect_confirm_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.github_native
            || self.github_connection_state != "connected"
            || !self.github_disconnect_confirm
        {
            return None;
        }
        let busy = self.repository_busy();
        Some(
            row()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(10.))
                .border_t_1()
                .border_color(palette::rgb(BORDER).opacity(0.7))
                .child(div().flex_1().min_w_0().child(crate::cloud_settings::kit::title_with_tip(
                    "Disconnect GitHub?",
                    "This revokes your GitHub authorization and scoped Git credentials. Reconnect to use private repositories.",
                )))
                .child(
                    cs::button("keep-github-connected", "Keep connected", false, busy, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.github_disconnect_confirm = false;
                            cx.notify();
                        })),
                )
                .child(
                    cs::button("confirm-github-disconnect", "Disconnect", false, busy, busy)
                        .text_color(s::destructive_text())
                        .on_click(cx.listener(|this, _, _, cx| this.disconnect_github(cx))),
                ),
        )
    }

    /// A disconnect GitHub hasn't confirmed yet can be retried.
    pub(super) fn github_revoking_row(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.github_native || self.github_connection_state != "revoking" {
            return None;
        }
        let busy = self.repository_busy();
        Some(cs::setting_row(
            false,
            "Finish disconnecting GitHub",
            "GitHub has not confirmed revocation yet. Retry to finish safely.",
            Some(
                cs::button(
                    "retry-github-disconnect",
                    "Retry disconnect",
                    false,
                    busy,
                    busy,
                )
                .on_click(cx.listener(|this, _, _, cx| this.disconnect_github(cx)))
                .into_any_element(),
            ),
        ))
    }
    fn disconnect_github(&mut self, cx: &mut Context<Self>) {
        if self.repository_busy() {
            return;
        }
        self.call(
            "github-disconnect",
            methods::CLOUD_GITHUB_INSTALL,
            json!({"action":"disconnect"}),
            cx,
        );
        cx.notify();
    }
    /// The GitHub connection under way, one action at a time: finish in the
    /// browser, choose an account, enter the browser's code, or try again.
    /// Its status polls on its own, so there is nothing to refresh.
    pub(super) fn github_operation_rows(&self, cx: &mut Context<Self>) -> Option<Div> {
        let operation = self.github_operation.as_ref()?;
        let state = operation["state"].as_str().unwrap_or("failed");
        let busy = self
            .pending
            .values()
            .any(|p| matches!(p.kind, "github-select" | "github-confirm" | "github-cancel"));
        let finished = matches!(state, "expired" | "cancelled" | "failed");
        let login = operation["user"]["login"].as_str();
        let (title, description) = match state {
            "choosing" => (
                "Choose a GitHub account",
                "Pick the account or organization whose repositories Zuse should use.".to_owned(),
            ),
            "confirming" => (
                "Finish in your browser",
                format!(
                    "Your browser signed in as {}. Zuse continues here on its own. If you didn't just sign in to GitHub yourself, cancel.",
                    login.unwrap_or("a GitHub account")
                ),
            ),
            "expired" => (
                "GitHub sign-in expired",
                "Start again to connect GitHub.".to_owned(),
            ),
            "cancelled" => (
                "GitHub sign-in cancelled",
                "Start again to connect GitHub.".to_owned(),
            ),
            "failed" => (
                "GitHub didn't connect",
                "Start again to connect GitHub.".to_owned(),
            ),
            _ => (
                "Finish in your browser",
                "Sign in to GitHub and install Zuse on the account whose repositories it should use. Zuse continues here on its own."
                    .to_owned(),
            ),
        };
        let mut body = column().child(cs::setting_row(true, title, description, None));
        if state == "confirming" {
            let ready = !self.github_code.read(cx).value(cx).trim().is_empty();
            let open = self.github_code_open;
            body = body.child(
                row()
                    .px(px(12.))
                    .pb(px(12.))
                    .gap(px(8.))
                    .items_center()
                    .when(open, |row| {
                        row.child(
                            s::field()
                                .h(px(28.))
                                .w(px(160.))
                                .child(self.github_code.clone()),
                        )
                        .child(
                            cs::button(
                                "github-confirm-code",
                                "Confirm",
                                true,
                                busy || !ready,
                                busy,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.github_confirm(cx))),
                        )
                    })
                    .when(!open, |row| {
                        row.child(
                            crate::connect_dialog::link("github-have-code", "Have a code?")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.github_code_open = true;
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1())
                    })
                    .child(
                        cs::button("github-operation-cancel", "Cancel", false, busy, false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.github_poll = None;
                                this.github_action("github-cancel", "cancel", None, cx);
                            })),
                    ),
            );
            // Its Cancel sits beside Confirm; nothing else to offer.
            return Some(body);
        }
        if state == "choosing"
            && let Some(installations) = operation["installations"].as_array()
        {
            for installation in installations {
                let Some(id) = installation["installationId"].as_i64() else {
                    continue;
                };
                let login = installation["accountLogin"]
                    .as_str()
                    .unwrap_or("GitHub account")
                    .to_owned();
                let suspended = installation["suspended"].as_bool().unwrap_or(false);
                body = body.child(cs::setting_row(
                    false,
                    login,
                    if suspended { "Suspended on GitHub" } else { "" },
                    Some(
                        cs::button(
                            SharedString::from(format!("github-installation-{id}")),
                            "Use",
                            false,
                            busy || suspended,
                            busy,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.github_action("github-select", "select", Some(id), cx)
                        }))
                        .into_any_element(),
                    ),
                ));
            }
        }
        if let Some(error) = &self.error {
            body = body.child(cs::setting_row(
                false,
                "Connection needs attention",
                error.clone(),
                None,
            ));
        }
        let install = (state == "choosing")
            .then(|| {
                operation["installUrl"]
                    .as_str()
                    .filter(|url| url.starts_with("https://github.com/apps/"))
                    .map(str::to_owned)
            })
            .flatten();
        let controls = row()
            .w_full()
            .gap(px(8.))
            .when(finished, |controls| {
                controls.child(
                    cs::button("github-operation-retry", "Start again", true, busy, false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.github_poll = None;
                            this.github_operation = None;
                            this.error = None;
                            this.call(
                                "github-install",
                                methods::CLOUD_GITHUB_INSTALL,
                                serde_json::json!({}),
                                cx,
                            );
                        })),
                )
            })
            .when_some(install, |controls, url| {
                controls.child(
                    cs::button(
                        "github-install-app",
                        "Install on another account",
                        false,
                        busy,
                        false,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                )
            })
            .child(div().flex_1())
            .child(
                cs::button(
                    "github-operation-cancel",
                    if finished { "Close" } else { "Cancel" },
                    false,
                    busy,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.github_poll = None;
                    this.github_action("github-cancel", "cancel", None, cx);
                })),
            );
        // The controls sit on their own row: a titleless setting row would
        // leave an empty line above them.
        Some(
            body.child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(palette::rgb(BORDER))
                    .child(controls),
            ),
        )
    }
}
#[cfg(test)]
mod confirm_link_tests {
    use super::*;
    use std::prelude::v1::test;
    fn waiting(panel: &mut RepositoryPanel, state: &str, cx: &mut Context<RepositoryPanel>) {
        panel.bind_owner(Some(("account".into(), None)), cx);
        panel.github_operation = Some(json!({"operationId":"op-mine","state":state}));
    }
    fn confirms(panel: &RepositoryPanel) -> usize {
        panel
            .pending
            .values()
            .filter(|p| p.kind == "github-confirm")
            .count()
    }
    #[gpui::test]
    fn only_the_operation_this_app_started_is_confirmed(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::<Value>::new()));
        let seen = sent.clone();
        let panel = window.root(cx).unwrap();
        cx.update(|cx| {
            cx.subscribe(&panel, move |_, event: &Request, _| {
                if let Request::Call { params, .. } = event {
                    seen.borrow_mut().push(params.clone());
                }
            })
            .detach()
        });
        window
            .update(cx, |panel, _, cx| {
                // Nothing pending: a link someone else started is ignored.
                assert!(!panel.confirm_github_from_link("op-mine", "ABCD-EFGH", cx));
                waiting(panel, "confirming", cx);
                assert!(!panel.confirm_github_from_link("op-theirs", "ABCD-EFGH", cx));
                assert!(!panel.confirm_github_from_link("", "ABCD-EFGH", cx));
                assert_eq!(confirms(panel), 0);
                // Its own operation is confirmed once, with no clicks.
                assert!(panel.confirm_github_from_link("op-mine", "ABCDEFGH", cx));
                assert!(!panel.confirm_github_from_link("op-mine", "ABCDEFGH", cx));
                assert_eq!(confirms(panel), 1);
            })
            .unwrap();
        {
            let sent = sent.borrow();
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["action"], "confirm");
            assert_eq!(sent[0]["operationId"], "op-mine");
            assert_eq!(sent[0]["confirmationCode"], "ABCDEFGH");
            assert_eq!(sent[0]["expectedAccountId"], "account");
        }
        window
            .update(cx, |panel, _, cx| {
                let id = *panel.pending.keys().next().unwrap();
                panel.receive(
                    id,
                    Ok(json!({"accountId":"account","organizationId":null,"data":{}})),
                    cx,
                );
                assert!(panel.github_operation.is_none());
                assert_eq!(
                    panel.notice.as_deref(),
                    Some("GitHub connected. Choose your repositories below.")
                );
            })
            .unwrap();
    }
}

static GITHUB_RETURN_PORT: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

/// The local port this app listens on for the browser to hand back GitHub's
/// code, or `None` when it couldn't listen.
pub fn set_github_return_port(port: Option<u16>) {
    GITHUB_RETURN_PORT.store(port.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
}

/// Tells the cloud server's connect page where this app is listening, so
/// the browser comes back here instead of through a `zuse://` link.
fn with_return_port(url: &str) -> String {
    match GITHUB_RETURN_PORT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => url.to_owned(),
        port if url.contains("/v1/cloud/github/connect?") => format!("{url}&port={port}"),
        _ => url.to_owned(),
    }
}
