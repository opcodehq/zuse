//! The sign-in dialog for one coding agent, in onboarding and Settings
//! alike: a device code to copy and approve, Google's page and its code, a
//! setup token or an API key, and then what happened — waiting, expired,
//! failed or connected. Drawn with [`crate::connect_dialog`].
use super::*;
use crate::connect_dialog::{self as dialog, Kind, Over, Tone};

/// What the dialog's body says for the sign-in, and its primary action.
struct Parts {
    body: Div,
    primary: Option<AnyElement>,
    /// Whether the other way to connect may be offered.
    alternative: bool,
}

/// Why a sign-in failed, in words, from the server's error code.
pub(super) fn login_error(code: Option<&str>) -> Option<&'static str> {
    match code {
        Some("auth_account_mismatch") => Some(
            "That was a different account. Sign in with the original one, or add it as another account.",
        ),
        Some("auth_identity_review_required") => Some(
            "This connection needs a review before it can be reused. Add another account instead.",
        ),
        Some("auth_code_rejected") => {
            Some("Google didn't accept that code. Start sign-in again for a new one.")
        }
        Some("auth_token_rejected") => {
            Some("That wasn't accepted. Make a new one and paste all of it.")
        }
        Some("auth_verification_timeout") => Some("Checking it took too long. Try again."),
        Some("auth_tool_unavailable") => {
            Some("Antigravity sign-in isn't available on this server yet.")
        }
        _ => None,
    }
}

/// The other way to connect, offered at the footer's left.
pub(super) fn alternative(
    agent: AgentId,
    method: ConnectionMethod,
) -> Option<(&'static str, ConnectionMethod)> {
    match (agent, method) {
        (AgentId::Antigravity, _) => None,
        (_, ConnectionMethod::DeviceCode) | (AgentId::Claude, ConnectionMethod::SetupToken) => {
            Some(("Use an API key instead", ConnectionMethod::ApiKey))
        }
        (AgentId::Claude, _) => Some(("Use a setup token instead", ConnectionMethod::SetupToken)),
        (_, ConnectionMethod::ApiKey) => Some(("Sign in instead", sign_in_method(agent))),
        _ => None,
    }
}

/// The page of the docs that walks through connecting this agent, with
/// pictures. The other agents have none yet.
fn guide(agent: AgentId) -> Option<&'static str> {
    match agent {
        AgentId::Claude => Some("https://docs.zuse.sh/how-to/connect-claude-code/"),
        AgentId::Codex => Some("https://docs.zuse.sh/how-to/connect-codex/"),
        AgentId::Grok | AgentId::Antigravity => None,
    }
}

/// Who issues the agent's API keys.
fn key_issuer(agent: AgentId) -> &'static str {
    match agent {
        AgentId::Claude => "Anthropic",
        AgentId::Codex => "OpenAI",
        AgentId::Grok => "xAI",
        AgentId::Antigravity => "Google",
    }
}

/// What a connected agent's cloud chats run on.
fn runs_on(agent: AgentId, method: ConnectionMethod) -> String {
    if method == ConnectionMethod::ApiKey {
        return "your API key".into();
    }
    match agent {
        AgentId::Claude => "your Claude plan",
        AgentId::Codex => "your ChatGPT plan",
        AgentId::Grok => "your SuperGrok plan",
        AgentId::Antigravity => "your Google account",
    }
    .into()
}

/// Whether signing in to a connection in this state renews an account that
/// was connected before.
fn replaces(state: ConnectionState) -> bool {
    !matches!(state, ConnectionState::Pending | ConnectionState::Revoked)
}

impl RepositoryPanel {
    /// The open sign-in as a dialog over `over`, or what it just connected.
    /// Workspace keys keep their form in the workspace section.
    pub(super) fn agent_dialog(
        &self,
        over: Over,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let card = match self.agents.edit {
            Some((agent, method)) if self.agents.form_owner != ConnectionOwner::Shared => {
                self.sign_in_card(agent, method, busy, cx)
            }
            Some(_) => return None,
            None => self.connected_card(self.agents.connected?, cx),
        };
        // In place, the card takes the form column's width outright, so
        // wrapped lines are measured at the width they are drawn at.
        let card = card.when(over == Over::InPlace, |v| v.w_full());
        Some(dialog::modal(
            "agent-connect-scrim",
            self.viewport,
            over,
            card,
        ))
    }

    fn sign_in_card(
        &self,
        agent: AgentId,
        method: ConnectionMethod,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let operation = self.agents.operation.as_ref().filter(|o| o.agent == agent);
        let replacing = self.agent_replacing();
        let title = match (replacing, method) {
            (true, ConnectionMethod::ApiKey) => format!("Replace {} key", agent_name(agent)),
            (true, ConnectionMethod::SetupToken) => format!("Replace {} token", agent_name(agent)),
            (true, _) => format!("Sign in to {} again", product_name(agent)),
            (false, _) => format!("Connect {}", product_name(agent)),
        };
        let subtitle = match method {
            ConnectionMethod::DeviceCode => {
                format!("Sign in to {} with a one-time code.", provider(agent))
            }
            ConnectionMethod::GoogleSignIn => "Sign in with your Google account.".into(),
            ConnectionMethod::SetupToken => {
                "Use a setup token from your Claude subscription.".into()
            }
            ConnectionMethod::ApiKey => {
                format!("Use an API key from {}.", key_issuer(agent))
            }
        };
        let parts = match method {
            ConnectionMethod::DeviceCode => self.device_code_parts(agent, operation, busy, cx),
            ConnectionMethod::GoogleSignIn => self.google_parts(operation, busy, cx),
            ConnectionMethod::SetupToken | ConnectionMethod::ApiKey => {
                self.credential_parts(agent, method, replacing, busy, cx)
            }
        };
        let mut body = parts.body;
        // A failed attempt says why, in the place the next step would go.
        let failure = operation
            .filter(|o| o.state == LoginState::Error)
            .map(|o| o.error_code.as_deref())
            .or(match &self.agents.check {
                Check::Refused(code) => Some(code.as_deref()),
                Check::None | Check::Waiting(_) => None,
            })
            .map(login_error);
        if let Some(message) = self.agents.error.clone() {
            body = body.child(dialog::notice(Tone::Error, message, None));
        } else if let Some(detail) = failure {
            body = body.child(dialog::notice(
                Tone::Error,
                "Signing in didn't finish",
                Some(
                    detail
                        .unwrap_or("Try again, or use another way to connect.")
                        .into(),
                ),
            ));
        }
        if let Some(url) = guide(agent) {
            // Its own row, so the link is only as wide as its words.
            body = body.child(
                div().flex().child(
                    dialog::link("agent-connect-guide", "See every step, with pictures")
                        .on_click(move |_, _, cx| cx.open_url(url)),
                ),
            );
        }
        let requesting = self.agent_requesting();
        let leading =
            alternative(agent, method)
                .filter(|_| parts.alternative && !requesting)
                .map(|(label, next)| {
                    dialog::link("agent-switch-method", label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switch_agent_method(agent, next, cx)
                        }))
                        .into_any_element()
                });
        let mut actions = vec![
            dialog::button("close-agent-connection", "Cancel", Kind::Quiet, true)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_agent_edit(cx)))
                .into_any_element(),
        ];
        actions.extend(parts.primary);
        dialog::card("agent-connect-dialog", title.clone())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.cancel_agent_edit(cx);
                    cx.stop_propagation();
                }
            }))
            .child(dialog::header(
                Some(dialog::mark_tile(agent_mark(agent)).into_any_element()),
                title,
                subtitle,
                Some(
                    dialog::close("agent-connect-close")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_agent_edit(cx))),
                ),
            ))
            .child(body)
            .child(dialog::footer(leading, actions))
    }

    /// Whether the dialog signs an existing connection in again, rather
    /// than adding one. A new sign-in's connection is in the list as pending
    /// until it is connected.
    fn agent_replacing(&self) -> bool {
        self.agents
            .selection
            .as_ref()
            .and_then(|binding| binding.connection.as_deref())
            .is_some_and(|id| {
                self.agents
                    .connections
                    .iter()
                    .any(|c| c.connection_id == id && replaces(c.state))
            })
    }

    /// Whether a sign-in or credential request is on its way, or the server
    /// is still trying the credential.
    fn agent_requesting(&self) -> bool {
        matches!(self.agents.check, Check::Waiting(_))
            || self
                .pending
                .values()
                .any(|p| matches!(p.kind, "agent-login" | "agent-configure"))
    }

    /// Whether this sign-in may be submitted, or the server is too old to
    /// sign this connection in again.
    fn agent_allowed(&self, reconfigure: bool) -> bool {
        let supported = if reconfigure {
            self.agents.supports_reconfigure
        } else {
            self.agents.supports_reconnect
        };
        self.agents
            .selection
            .as_ref()
            .is_some_and(|binding| binding.can_submit(supported))
    }

    /// Codex and Grok: copy a one-time code, approve it on the provider's
    /// page, then wait.
    fn device_code_parts(
        &self,
        agent: AgentId,
        operation: Option<&LoginOperation>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Parts {
        let waiting = operation
            .is_some_and(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing));
        let code = operation
            .filter(|_| waiting)
            .and_then(|o| o.verification_code.clone());
        let url = operation
            .filter(|_| waiting)
            .and_then(|o| o.verification_url.clone())
            .filter(|u| u.starts_with("https://"));
        let mut body = dialog::body();
        if code.is_some() || url.is_some() {
            let mut number = 0;
            if let Some(code) = code {
                number += 1;
                let copy = code.clone();
                body = body.child(dialog::step(
                    number,
                    "Copy this code",
                    dialog::code_block(
                        "copy-agent-device-code",
                        code,
                        self.agents.copied.is_some(),
                    )
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.copy_agent_code(copy.clone(), cx)),
                    ),
                ));
            }
            if let Some(url) = url {
                number += 1;
                let label = if number == 1 {
                    format!("Sign in on {}", provider(agent))
                } else {
                    format!("Paste it on {}", provider(agent))
                };
                body = body.child(dialog::step(
                    number,
                    label,
                    dialog::open_button(
                        "open-agent-verification",
                        format!("Open {}", provider(agent)),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                ));
            }
            body = body.child(dialog::waiting(
                "agent-sign-in-wait",
                format!("Waiting for you to approve on {}…", provider(agent)),
            ));
            return Parts {
                body,
                primary: None,
                alternative: true,
            };
        }
        if waiting || self.agent_requesting() {
            return Parts {
                body: body.child(dialog::pending_block(
                    "agent-sign-in-code",
                    "Getting a one-time code…",
                )),
                primary: None,
                alternative: false,
            };
        }
        if !self.agent_allowed(false) {
            return Parts {
                body: body.child(dialog::notice(
                    Tone::Warning,
                    "Update the server to sign this connection in again.",
                    None,
                )),
                primary: None,
                alternative: true,
            };
        }
        let label = match operation.map(|o| o.state) {
            Some(LoginState::Expired) => {
                body = body.child(dialog::notice(
                    Tone::Warning,
                    "That code expired",
                    Some("Get a new code to keep going.".into()),
                ));
                "Get a new code"
            }
            Some(LoginState::Error) => "Try again",
            _ => {
                body = body.child(dialog::hint(format!(
                    "You'll get a code to approve on {}.",
                    provider(agent)
                )));
                "Get a code"
            }
        };
        Parts {
            body,
            primary: Some(
                dialog::button("submit-agent-connection", label, Kind::Primary, !busy)
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.submit_agent(cx)))
                    })
                    .into_any_element(),
            ),
            alternative: true,
        }
    }

    /// Antigravity: open Google's page, then paste the code it shows.
    fn google_parts(
        &self,
        operation: Option<&LoginOperation>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Parts {
        let waiting = operation
            .is_some_and(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing));
        let url = operation
            .filter(|_| waiting)
            .and_then(|o| o.verification_url.clone())
            .filter(|u| u.starts_with("https://accounts.google.com/"));
        let awaiting = operation.is_some_and(|o| o.awaiting_code);
        let mut body = dialog::body();
        if let Some(url) = url.clone().filter(|_| awaiting) {
            let filled = !self.agents.secret.read(cx).value(cx).trim().is_empty();
            let sending = self.pending.values().any(|p| p.kind == "agent-code");
            let enabled = filled && !busy && !sending;
            body = body
                .child(dialog::step(
                    1,
                    "Sign in with Google",
                    dialog::open_button("open-agent-verification", "Open Google sign-in")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                ))
                .child(dialog::step(
                    2,
                    "Paste the code Google shows",
                    dialog::field(self.agents.secret.clone()),
                ));
            return Parts {
                body,
                primary: Some(
                    dialog::button(
                        "submit-agent-login-code",
                        if sending { "Signing in…" } else { "Continue" },
                        Kind::Primary,
                        enabled,
                    )
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.submit_agent(cx)))
                    })
                    .into_any_element(),
                ),
                alternative: false,
            };
        }
        if url.is_some() {
            return Parts {
                body: body.child(dialog::pending_block(
                    "agent-sign-in-finish",
                    "Finishing sign-in…",
                )),
                primary: None,
                alternative: false,
            };
        }
        if waiting || self.agent_requesting() {
            return Parts {
                body: body.child(dialog::pending_block(
                    "agent-sign-in-google",
                    "Opening Google sign-in…",
                )),
                primary: None,
                alternative: false,
            };
        }
        if !self.agent_allowed(false) {
            return Parts {
                body: body.child(dialog::notice(
                    Tone::Warning,
                    "Update the server to sign this connection in again.",
                    None,
                )),
                primary: None,
                alternative: false,
            };
        }
        let label = match operation.map(|o| o.state) {
            Some(LoginState::Expired) => {
                body = body.child(dialog::notice(
                    Tone::Warning,
                    "That sign-in expired",
                    Some("Start again to get a new Google page.".into()),
                ));
                "Start again"
            }
            Some(LoginState::Error) => "Try again",
            _ => {
                body = body.child(dialog::hint(
                    "Google opens in your browser and shows a code to paste here.",
                ));
                "Sign in with Google"
            }
        };
        Parts {
            body,
            primary: Some(
                dialog::button("submit-agent-connection", label, Kind::Primary, !busy)
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.submit_agent(cx)))
                    })
                    .into_any_element(),
            ),
            alternative: false,
        }
    }

    /// Claude's setup token, or any agent's API key: paste it, then verify.
    fn credential_parts(
        &self,
        agent: AgentId,
        method: ConnectionMethod,
        replacing: bool,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Parts {
        let waiting = self
            .agents
            .operation
            .as_ref()
            .filter(|o| o.agent == agent)
            .is_some_and(|o| matches!(o.state, LoginState::Queued | LoginState::Authorizing));
        let verifying = waiting || self.agent_requesting();
        let filled = !self.agents.secret.read(cx).value(cx).trim().is_empty();
        let allowed = self.agent_allowed(true);
        let mut body = dialog::body();
        if method == ConnectionMethod::SetupToken {
            body = body
                .child(dialog::step(
                    1,
                    "Run this in a terminal",
                    dialog::command_block(
                        "copy-setup-token-command",
                        "claude setup-token",
                        self.agents.copied.is_some(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.copy_agent_code("claude setup-token".into(), cx)
                    })),
                ))
                .child(dialog::step(
                    2,
                    "Paste the token it prints",
                    dialog::field(self.agents.secret.clone()),
                ));
        } else {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(dialog::field(self.agents.secret.clone()))
                    .child(dialog::hint(format!(
                        "Usage on this key is billed by {}.",
                        key_issuer(agent)
                    ))),
            );
        }
        if verifying {
            body = body.child(dialog::waiting("agent-credential-verify", "Verifying…"));
        } else if replacing && !allowed {
            body = body.child(dialog::notice(
                Tone::Warning,
                "Update the server to replace this credential.",
                None,
            ));
        }
        let enabled = filled && allowed && !busy && !verifying;
        let label = match (verifying, replacing) {
            (true, _) => "Verifying…",
            (false, true) => "Replace",
            (false, false) => "Connect",
        };
        Parts {
            body,
            primary: Some(
                dialog::button("submit-agent-connection", label, Kind::Primary, enabled)
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|this, _, _, cx| this.submit_agent(cx)))
                    })
                    .into_any_element(),
            ),
            alternative: true,
        }
    }

    /// The sign-in finished: what is connected and what it runs on.
    fn connected_card(&self, agent: AgentId, cx: &mut Context<Self>) -> Stateful<Div> {
        let connection = self
            .agents
            .connections
            .iter()
            .rev()
            .find(|c| c.agent == agent && c.state == ConnectionState::Connected);
        let method = connection
            .map(|c| c.method)
            .unwrap_or_else(|| sign_in_method(agent));
        let account = connection
            .and_then(|c| c.account_label.clone())
            .filter(|label| !label.trim().is_empty());
        let subtitle = match account {
            Some(account) => format!("Signed in as {account}."),
            None if method == ConnectionMethod::ApiKey => "Your key is saved.".into(),
            None => format!("Signed in to {}.", provider(agent)),
        };
        let detail = format!(
            "Your cloud chats can now run on {}.",
            runs_on(agent, method)
        );
        let title = format!("Connect {}", product_name(agent));
        dialog::card("agent-connected-dialog", title.clone())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if matches!(event.keystroke.key.as_str(), "escape" | "enter") {
                    this.dismiss_agent_connected(cx);
                    cx.stop_propagation();
                }
            }))
            .child(dialog::header(
                Some(dialog::mark_tile(agent_mark(agent)).into_any_element()),
                title,
                subtitle,
                Some(
                    dialog::close("agent-connected-close")
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_agent_connected(cx))),
                ),
            ))
            .child(dialog::body().child(dialog::success(
                format!("{} is connected", product_name(agent)),
                detail,
            )))
            .child(dialog::footer(
                None,
                vec![
                    dialog::button("agent-connected-done", "Done", Kind::Primary, true)
                        .on_click(cx.listener(|this, _, _, cx| this.dismiss_agent_connected(cx)))
                        .into_any_element(),
                ],
            ))
    }

    /// Closes the "connected" dialog.
    pub(super) fn dismiss_agent_connected(&mut self, cx: &mut Context<Self>) {
        self.agents.connected = None;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    fn reply(
        panel: &mut RepositoryPanel,
        kind: &str,
        data: Value,
        cx: &mut Context<RepositoryPanel>,
    ) {
        let id = *panel
            .pending
            .iter()
            .find(|(_, p)| p.kind == kind)
            .map(|(id, _)| id)
            .unwrap_or_else(|| panic!("no {kind} request"));
        panel.receive(
            id,
            Ok(json!({"accountId":"account","organizationId":null,"data":data})),
            cx,
        );
    }

    fn operation(state: &str) -> Value {
        json!({
            "operationId": "op-1", "connectionId": "codex-new", "agent": "codex",
            "state": state, "verificationUrl": "https://example.com/device",
            "verificationCode": "WDJB-MJHT", "expiresAt": 4_102_444_800_000_i64,
            "errorCode": null,
        })
    }

    #[gpui::test]
    fn a_finished_sign_in_stays_in_the_dialog_as_connected_until_dismissed(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        let sent = std::rc::Rc::new(std::cell::RefCell::new(Vec::<(String, Value)>::new()));
        let seen = sent.clone();
        let panel = window.root(cx).unwrap();
        cx.update(|cx| {
            cx.subscribe(&panel, move |_, event: &Request, _| {
                if let Request::Call { method, params, .. } = event {
                    seen.borrow_mut().push((method.to_string(), params.clone()));
                }
            })
            .detach()
        });
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("account".into(), None)), cx);
                panel.agents.supports_reconnect = true;
                panel.fixture_connect_agent(AgentId::Codex, cx);
                // Opening the dialog starts the device sign-in at once.
                assert_eq!(
                    panel.agents.edit,
                    Some((AgentId::Codex, ConnectionMethod::DeviceCode))
                );
                reply(panel, "agent-login", operation("authorizing"), cx);
                assert!(!panel.agent_replacing());
                assert!(panel.agents.connected.is_none());
                panel.agents.poll = None;
                panel.receive_agents("agent-operation", operation("connected"), cx);
                assert!(panel.agents.edit.is_none());
                assert_eq!(panel.agents.connected, Some(AgentId::Codex));
                // Onboarding keeps the dialog in the step's place until Done.
                assert!(panel.agent_dialog_open());
                panel.dismiss_agent_connected(cx);
                assert!(panel.agents.connected.is_none());
                assert!(!panel.agent_dialog_open());
            })
            .unwrap();
        let sent = sent.borrow();
        let login: Vec<_> = sent
            .iter()
            .filter(|(method, _)| method == methods::CLOUD_AGENT_LOGIN)
            .collect();
        assert_eq!(login.len(), 1);
        assert_eq!(login[0].1["agent"], "codex");
        assert_eq!(
            login[0].1["connectionScope"],
            json!(ConnectionOwner::Member)
        );
    }

    /// Saving a token answers before the server has tried it.
    #[gpui::test]
    fn a_pasted_token_is_connected_only_once_the_server_has_tried_it(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        let row = |id: &str, state: &str, code: Value| {
            json!({
                "connectionId": id, "agent": "claude", "method": "setup-token",
                "state": state, "accountLabel": null, "expiresAt": null,
                "version": 1, "errorCode": code,
            })
        };
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("account".into(), None)), cx);
                panel.account_feed_live = true;
                panel.fixture_connect_agent(AgentId::Claude, cx);
                let edit = panel.agents.edit;
                let first = panel.agents.selection.clone().unwrap().idempotency_key;

                panel.receive_agents("agent-configure", row("c-1", "pending", Value::Null), cx);
                assert!(panel.agents.connected.is_none());
                assert_eq!(panel.agents.edit, edit);
                assert!(panel.agent_requesting());
                assert!(panel.agents.poll.is_some());

                let refused = row("c-1", "error", json!("auth_token_rejected"));
                let list = json!({"connections": [], "failedSignIns": [refused]});
                panel.receive_agents("agents", list, cx);
                assert!(panel.agents.connected.is_none());
                assert_eq!(panel.agents.edit, edit);
                assert_eq!(
                    panel.agents.check,
                    Check::Refused(Some("auth_token_rejected".into()))
                );
                assert!(!panel.agent_requesting());
                assert_ne!(
                    panel.agents.selection.as_ref().unwrap().idempotency_key,
                    first
                );

                panel.receive_agents("agent-configure", row("c-2", "pending", Value::Null), cx);
                let list = json!({"connections": [row("c-2", "connected", Value::Null)]});
                panel.receive_agents("agents", list, cx);
                assert_eq!(panel.agents.connected, Some(AgentId::Claude));
                assert!(panel.agents.edit.is_none());
                assert_eq!(panel.agents.check, Check::None);
            })
            .unwrap();
    }

    #[gpui::test]
    fn connecting_another_agent_clears_the_connected_dialog(cx: &mut TestAppContext) {
        cx.update(crate::initialize);
        let window = cx.add_window(RepositoryPanel::new);
        window
            .update(cx, |panel, _, cx| {
                panel.bind_owner(Some(("account".into(), None)), cx);
                panel.agents.connected = Some(AgentId::Codex);
                panel.fixture_connect_agent(AgentId::Claude, cx);
                assert!(panel.agents.connected.is_none());
                assert_eq!(
                    panel.agents.edit,
                    Some((AgentId::Claude, ConnectionMethod::SetupToken))
                );
            })
            .unwrap();
    }

    #[test]
    fn each_method_offers_the_other_way_to_connect() {
        assert_eq!(
            alternative(AgentId::Codex, ConnectionMethod::DeviceCode),
            Some(("Use an API key instead", ConnectionMethod::ApiKey))
        );
        assert_eq!(
            alternative(AgentId::Claude, ConnectionMethod::ApiKey),
            Some(("Use a setup token instead", ConnectionMethod::SetupToken))
        );
        assert_eq!(
            alternative(AgentId::Grok, ConnectionMethod::ApiKey),
            Some(("Sign in instead", ConnectionMethod::DeviceCode))
        );
        assert_eq!(
            alternative(AgentId::Antigravity, ConnectionMethod::GoogleSignIn),
            None
        );
        assert!(login_error(Some("auth_account_mismatch")).is_some());
        assert_eq!(login_error(None), None);
    }

    #[test]
    fn a_first_sign_in_is_not_called_signing_in_again() {
        assert!(!replaces(ConnectionState::Pending));
        assert!(!replaces(ConnectionState::Revoked));
        assert!(replaces(ConnectionState::Connected));
        assert!(replaces(ConnectionState::ReconnectRequired));
        assert!(replaces(ConnectionState::Error));
    }

    /// The pages the dialog links to are the ones the docs publish.
    #[test]
    fn a_guide_is_a_page_of_the_docs() {
        let docs =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/docs/content/docs");
        for agent in [AgentId::Claude, AgentId::Codex] {
            let path = guide(agent)
                .unwrap()
                .strip_prefix("https://docs.zuse.sh/")
                .unwrap()
                .trim_end_matches('/');
            assert!(docs.join(format!("{path}.mdx")).is_file(), "{path}");
        }
        assert_eq!(guide(AgentId::Grok), None);
    }
}
