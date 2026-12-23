//! Settings → Pull requests → Code hosts: where this computer reads and opens
//! pull requests. A sign-in belongs to the computer, whichever account or
//! workspace is open. A token goes to the engine once and never comes back.

use gpui::{AnyElement, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use serde_json::json;
use zuse_protocol::code_hosts::{CodeHostConnection, CodeHostKind, CodeHostSource, CodeHosts};
use zuse_rpc::methods;
use zuse_viewport::input::{Submitted, TextInput};

use crate::popover;
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// A host the connect dialog offers.
struct Choice {
    kind: CodeHostKind,
    label: &'static str,
    /// What its address is called and looks like, when it can be elsewhere.
    address: Option<(&'static str, &'static str)>,
    address_required: bool,
    access: &'static str,
}

const CHOICES: [Choice; 4] = [
    Choice {
        kind: CodeHostKind::Gitlab,
        label: "GitLab",
        address: Some(("Server address", "gitlab.com")),
        address_required: false,
        access: "Needs the api scope.",
    },
    Choice {
        kind: CodeHostKind::Bitbucket,
        label: "Bitbucket",
        address: None,
        address_required: false,
        access: "Needs to read your account, repositories and pipelines, and to write pull requests.",
    },
    Choice {
        kind: CodeHostKind::Gitea,
        label: "Gitea or Forgejo",
        address: Some(("Server address", "codeberg.org")),
        address_required: true,
        access: "Needs to read your user, and to write repositories and issues.",
    },
    Choice {
        kind: CodeHostKind::Azure,
        label: "Azure DevOps",
        address: Some(("Organization", "dev.azure.com/your-organization")),
        address_required: true,
        access: "Needs to write code, and to read builds and identities.",
    },
];

/// Where a token is made, once enough of the address is typed to know.
fn token_page(kind: CodeHostKind, typed: &str) -> Option<String> {
    let typed = typed.trim().trim_end_matches('/');
    let server = |address: &str| {
        if address.contains("://") {
            address.to_owned()
        } else {
            format!("https://{address}")
        }
    };
    match kind {
        CodeHostKind::Github => None,
        CodeHostKind::Gitlab => Some(format!(
            "{}/-/user_settings/personal_access_tokens?name=Zuse&scopes=api",
            server(if typed.is_empty() {
                "gitlab.com"
            } else {
                typed
            })
        )),
        CodeHostKind::Bitbucket => {
            Some("https://id.atlassian.com/manage-profile/security/api-tokens".into())
        }
        _ if typed.is_empty() => None,
        CodeHostKind::Gitea => Some(format!("{}/user/settings/applications", server(typed))),
        CodeHostKind::Azure => {
            let address = if typed.contains(['.', '/']) {
                server(typed)
            } else {
                server(&format!("dev.azure.com/{typed}"))
            };
            Some(format!("{address}/_usersSettings/tokens"))
        }
    }
}

struct Form {
    choice: usize,
    address: Entity<TextInput>,
    username: Entity<TextInput>,
    token: Entity<TextInput>,
    busy: bool,
    error: Option<SharedString>,
    _address_events: [Subscription; 2],
    _events: Vec<Subscription>,
}

pub(super) struct CodeHostsSection {
    state: Entity<AppState>,
    /// The Zuse for GitHub row, which the page owns. Handed over for one paint.
    pub(super) github_app: Option<AnyElement>,
    loading: bool,
    connections: Option<Vec<CodeHostConnection>>,
    error: Option<SharedString>,
    form: Option<Form>,
    host_select: widgets::SelectState,
    /// The connection being removed.
    removing: Option<String>,
}

impl CodeHostsSection {
    pub(super) fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // The engine can connect after the page opened.
        cx.observe(&state, |section: &mut Self, _, cx| {
            if section.connections.is_none() && section.error.is_none() {
                section.refresh(cx);
            }
        })
        .detach();
        let mut section = Self {
            state,
            github_app: None,
            loading: false,
            connections: None,
            error: None,
            form: None,
            host_select: Default::default(),
            removing: None,
        };
        section.refresh(cx);
        section
    }

    /// Checks every sign-in again. The rows shown stay until the answer.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.loading {
            self.call(methods::GET_CODE_HOSTS, json!({}), cx);
        }
    }

    /// Whether a row comes before the Zuse for GitHub one.
    pub(super) fn starts_with_github(&self) -> bool {
        match &self.connections {
            Some(rows) => rows.iter().any(|row| row.kind == CodeHostKind::Github),
            None => self.error.is_none(),
        }
    }

    /// Every method here answers with the connections as they now are.
    fn call(&mut self, method: &'static str, params: serde_json::Value, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.loading |= method == methods::GET_CODE_HOSTS;
        cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(method, params)
                .await
                .map_err(|error| error.to_string())
                .and_then(|value| {
                    serde_json::from_value::<CodeHosts>(value).map_err(|error| error.to_string())
                });
            let _ = this.update(cx, |section, cx| {
                section.removing = None;
                if method == methods::GET_CODE_HOSTS {
                    section.loading = false;
                }
                match result {
                    Ok(hosts) => {
                        section.connections = Some(hosts.connections);
                        section.error = None;
                        if method == methods::CONNECT_CODE_HOST {
                            section.form = None;
                        }
                    }
                    Err(error) => match &mut section.form {
                        Some(form) if method == methods::CONNECT_CODE_HOST => {
                            form.busy = false;
                            form.error = Some(error.into());
                        }
                        _ => section.error = Some(error.into()),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn dismiss_on_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.host_select.is_open() {
            widgets::close_select(self, |section| &mut section.host_select, cx);
            return true;
        }
        match &self.form {
            Some(form) if form.busy => true,
            Some(_) => {
                self.form = None;
                cx.notify();
                true
            }
            None => false,
        }
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let username = cx.new(|cx| TextInput::new("", window, cx));
        let token = cx.new(|cx| TextInput::password("", window, cx));
        let (address, events) = Self::address_input(0, window, cx);
        let mut typed: Vec<_> = [&username, &token]
            .map(|input| cx.subscribe(input, |section, _, _: &Submitted, cx| section.connect(cx)))
            .into();
        // Whether Connect is ready follows typing.
        typed.push(cx.observe(&token, |_, _, cx| cx.notify()));
        self.form = Some(Form {
            choice: 0,
            address,
            username,
            token,
            busy: false,
            error: None,
            _address_events: events,
            _events: typed,
        });
        cx.notify();
    }

    /// Each host's address looks different, so it has an input of its own.
    fn address_input(
        choice: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<TextInput>, [Subscription; 2]) {
        let placeholder = CHOICES[choice].address.map_or("", |(_, example)| example);
        let input = cx.new(|cx| TextInput::new(placeholder, window, cx));
        let events = [
            cx.subscribe(&input, |section, _, _: &Submitted, cx| section.connect(cx)),
            // Where a token is made follows typing.
            cx.observe(&input, |_, _, cx| cx.notify()),
        ];
        (input, events)
    }

    /// Another host has another address; what was typed below it stays.
    fn choose(&mut self, choice: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (address, events) = Self::address_input(choice, window, cx);
        if let Some(form) = &mut self.form {
            form.choice = choice;
            form.address = address;
            form._address_events = events;
            form.error = None;
        }
        cx.notify();
    }

    fn ready(&self, cx: &gpui::App) -> bool {
        self.form.as_ref().is_some_and(|form| {
            let filled = |input: &Entity<TextInput>| !input.read(cx).value(cx).trim().is_empty();
            !form.busy
                && filled(&form.token)
                && (!CHOICES[form.choice].address_required || filled(&form.address))
        })
    }

    fn connect(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some(form) = &mut self.form else {
            return;
        };
        form.busy = true;
        form.error = None;
        let value = |input: &Entity<TextInput>| input.read(cx).value(cx).trim().to_owned();
        let params = json!({
            "kind": CHOICES[form.choice].kind,
            "address": value(&form.address),
            "username": value(&form.username),
            "token": value(&form.token),
        });
        self.call(methods::CONNECT_CODE_HOST, params, cx);
        cx.notify();
    }

    fn row(
        &self,
        first: bool,
        connection: &CodeHostConnection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let text = |text: String| div().child(text).into_any_element();
        let mut facts = vec![text(connection.address.clone())];
        match (&connection.error, &connection.account) {
            (Some(error), _) => facts.push(
                div()
                    .text_color(theme.danger)
                    .child(error.clone())
                    .into_any_element(),
            ),
            (None, Some(account)) => facts.push(text(format!("Signed in as {account}"))),
            (None, None) => facts.push(text("Signed in".into())),
        }
        if let (Some(tool), None) = (&connection.tool, &connection.error) {
            facts.push(text(format!("{tool} CLI")));
        }
        // GitHub signs out where it signed in: with `gh`, or the row below.
        let disconnect = (connection.source == CodeHostSource::Token
            && connection.kind != CodeHostKind::Github)
            .then(|| {
                let id = connection.id.clone();
                let busy = self.removing.as_deref() == Some(id.as_str());
                widgets::text_action(theme, widgets::ActionTone::Quiet, "Disconnect")
                    .id(SharedString::from(format!("code-host-disconnect-{id}")))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Disconnect {}", connection.address))
                    .tab_index(0)
                    .when(busy, |button| button.opacity(0.5))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .on_click(cx.listener(move |section, _, _, cx| {
                                section.removing = Some(id.clone());
                                section.call(
                                    methods::DISCONNECT_CODE_HOST,
                                    json!({ "id": id }),
                                    cx,
                                );
                                cx.notify();
                            }))
                    })
            });
        widgets::card_row(theme, first)
            .child(widgets::row_tile(
                theme,
                crate::icons::code_host(connection.kind),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(theme, connection.name.clone()))
                    .child(widgets::meta_line(theme, facts)),
            )
            .children(disconnect)
    }

    fn dialog(
        &self,
        form: &Form,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choice = &CHOICES[form.choice];
        let field = |label: &'static str,
                     link: Option<AnyElement>,
                     input: AnyElement,
                     hint: Option<&'static str>| {
            div()
                .mt(px(14.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(widgets::field_label(theme, label))
                        .children(link),
                )
                .child(input)
                .children(hint.map(|hint| {
                    div()
                        .text_size(crate::typography::text_xs())
                        .text_color(theme.text_muted)
                        .child(hint)
                }))
        };
        let boxed = |input: &Entity<TextInput>| {
            popover::dialog_field(input.clone().into_any_element()).into_any_element()
        };
        let host = widgets::select("code-host-kind", "Host", theme, |section: &mut Self| {
            &mut section.host_select
        })
        .options(
            CHOICES
                .iter()
                .map(|choice| widgets::SelectOption::new(choice.label)),
            form.choice,
        )
        .width(320.)
        .on_select(|section, ix, window, cx| section.choose(ix, window, cx))
        .render(&self.host_select, cx);
        let create = token_page(choice.kind, &form.address.read(cx).value(cx)).map(|url| {
            widgets::text_action(theme, widgets::ActionTone::Quiet, "Create a token")
                .id("code-host-token-page")
                .role(gpui::Role::Link)
                .tab_index(0)
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&url))
                .into_any_element()
        });
        let ready = self.ready(cx);
        let card = popover::dialog_card(theme)
            .child(popover::dialog_title(theme, "Connect a code host"))
            .child(field("Host", None, host.into_any_element(), None))
            .children(
                choice
                    .address
                    .map(|(label, _)| field(label, None, boxed(&form.address), None)),
            )
            .when(choice.kind == CodeHostKind::Bitbucket, |card| {
                card.child(field(
                    "Atlassian email",
                    None,
                    boxed(&form.username),
                    Some("Leave empty for a repository, project or workspace token."),
                ))
            })
            .child(field(
                "Access token",
                create,
                boxed(&form.token),
                Some(choice.access),
            ))
            .children(
                form.error
                    .clone()
                    .map(|error| widgets::error_strip(theme, error)),
            )
            .child(
                popover::dialog_footer(theme)
                    .child(
                        popover::btn_ghost(theme, "Cancel", "code-host-cancel")
                            .id("code-host-cancel")
                            .on_click(cx.listener(|section, _, _, cx| {
                                if section.form.as_ref().is_some_and(|form| !form.busy) {
                                    section.form = None;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        popover::btn_primary(
                            theme,
                            if form.busy {
                                "Connecting…"
                            } else {
                                "Connect"
                            },
                        )
                        .id("code-host-connect")
                        .when(!ready, |button| button.opacity(0.5))
                        .on_click(cx.listener(|section, _, _, cx| section.connect(cx))),
                    ),
            );
        popover::modal(
            "code-host-connect-modal",
            window.viewport_size(),
            card.into_any_element(),
        )
    }
}

impl Render for CodeHostsSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let connect = widgets::text_action(&theme, widgets::ActionTone::Outlined, "Connect")
            .id("code-hosts-connect")
            .role(gpui::Role::Button)
            .tab_index(0)
            .cursor_pointer()
            .on_click(cx.listener(|section, _, window, cx| section.open_form(window, cx)));
        let mut rows: Vec<AnyElement> = Vec::new();
        // GitHub's rows come first and stay together.
        let (github, others): (Vec<_>, Vec<_>) = self
            .connections
            .iter()
            .flatten()
            .cloned()
            .partition(|row| row.kind == CodeHostKind::Github);
        if self.connections.is_none() && self.error.is_none() {
            let loader =
                crate::loaders::retro_loader("code-hosts-loading", 14.0, theme.loader_glyph());
            rows.push(
                widgets::card_row(&theme, true)
                    .child(loader)
                    .child(widgets::meta_line(
                        &theme,
                        vec![div().child("Checking sign-ins…").into_any_element()],
                    ))
                    .into_any_element(),
            );
        }
        for connection in &github {
            let row = self.row(rows.is_empty(), connection, &theme, cx);
            rows.push(row.into_any_element());
        }
        rows.extend(self.github_app.take());
        for connection in &others {
            let row = self.row(rows.is_empty(), connection, &theme, cx);
            rows.push(row.into_any_element());
        }
        let rows = (!rows.is_empty()).then(|| widgets::section_card(&theme).mt_0().children(rows));
        let dialog = self
            .form
            .as_ref()
            .map(|form| self.dialog(form, &theme, window, cx));
        widgets::group_with_action(
            &theme,
            "Code hosts",
            "Signed in on this computer, with a token or the host's own CLI",
            Some(connect.into_any_element()),
        )
        .children(self.error.clone().map(|error| {
            div()
                .mb(px(8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(widgets::inline_error(&theme, error).flex_1())
                .child(
                    widgets::text_action(&theme, widgets::ActionTone::Outlined, "Retry")
                        .id("code-hosts-retry")
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .cursor_pointer()
                        .on_click(cx.listener(|section, _, _, cx| {
                            section.error = None;
                            section.refresh(cx);
                            cx.notify();
                        })),
                )
        }))
        .children(rows)
        .children(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_page_follows_the_typed_server() {
        for (kind, typed, page) in [
            (
                CodeHostKind::Gitlab,
                "",
                Some(
                    "https://gitlab.com/-/user_settings/personal_access_tokens?name=Zuse&scopes=api",
                ),
            ),
            (
                CodeHostKind::Gitea,
                "git.acme.dev/",
                Some("https://git.acme.dev/user/settings/applications"),
            ),
            (CodeHostKind::Gitea, " ", None),
            (
                CodeHostKind::Azure,
                "acme",
                Some("https://dev.azure.com/acme/_usersSettings/tokens"),
            ),
        ] {
            assert_eq!(token_page(kind, typed).as_deref(), page);
        }
    }
}
