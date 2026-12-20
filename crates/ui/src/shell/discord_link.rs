//! Putting a cloud Intern in Discord, from the Intern menu.
//!
//! Connecting adds the shared Zuse bot to a server in the browser; a switch per
//! server then lets people tag the Intern there by name. An Intern can instead
//! have its own bot. Discord only lets a person create one, so that part sends
//! them there and takes the token back.
use super::submenu::{INTERN_MENU_ROW_DISCORD, SubmenuHost, Trigger};
use super::*;
use std::collections::HashMap;
use zuse_viewport::input::{Submitted, TextInput};

const WIDTH: f32 = 288.0;
const DEVELOPER_PORTAL: &str = "https://discord.com/developers/applications";
/// Discord-side changes (the bot coming online, a code being sent) show up
/// while the menu stays open.
const REFRESH: std::time::Duration = std::time::Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bot {
    name: String,
    status: String,
    /// False when the bot only sees messages that mention it.
    reads_threads: bool,
    invite_url: String,
}
impl Bot {
    fn status_label(&self) -> &'static str {
        match self.status.as_str() {
            "online" => "Online",
            "connecting" => "Connecting…",
            _ => "Needs attention",
        }
    }
    /// What the owner has to fix before Discord lets the bot back in.
    fn problem(&self) -> Option<&'static str> {
        match self.status.as_str() {
            "token_invalid" => Some(
                "Discord no longer accepts this bot's token. Reset it on the bot's page and paste the new one.",
            ),
            "intents_refused" => {
                Some("Discord refused this bot's connection. Paste its token to try again.")
            }
            _ => None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Pairing {
    code: String,
}
/// A Discord server the viewer's workspace connected.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Server {
    id: String,
    name: String,
    /// The name people tag this Intern by there, once it was added.
    tag: Option<String>,
}
/// A finished browser sign-in to confirm.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Pending {
    id: String,
    user: String,
    server: Option<String>,
}
impl Pending {
    fn question(&self) -> String {
        match &self.server {
            Some(server) => format!(
                "Connect {server}, and {} as your Discord account?",
                self.user
            ),
            None => format!("Connect {} as your Discord account?", self.user),
        }
    }
}
/// The shared Zuse bot, where this cloud service runs one.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Shared {
    servers: Vec<Server>,
    pending: Option<Pending>,
}
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
struct View {
    #[serde(default)]
    shared: Option<Shared>,
    /// Where to continue connecting in a browser.
    #[serde(default)]
    url: Option<String>,
    bot: Option<Bot>,
    /// The viewer's linked Discord name.
    member: Option<String>,
    #[serde(default)]
    pairing: Option<Pairing>,
}

impl View {
    fn status_label(&self) -> &'static str {
        if let Some(bot) = &self.bot {
            return bot.status_label();
        }
        match &self.shared {
            Some(Shared {
                pending: Some(_), ..
            }) => "Confirm",
            Some(shared) if shared.servers.iter().any(|server| server.tag.is_some()) => "On",
            _ => "Not connected",
        }
    }
}
/// Only a page of the cloud service over HTTPS may open in the browser.
fn connect_url(url: &str) -> Option<&str> {
    url::Url::parse(url)
        .is_ok_and(|url| url.scheme() == "https" && url.path() == "/discord/oauth/start")
        .then_some(url)
}

#[derive(Default)]
pub(super) struct DiscordLinks {
    views: HashMap<String, Loadable<View>>,
    /// The Intern being kept fresh while its menu is open.
    watching: Option<(String, Task<()>)>,
    token: Option<(Entity<TextInput>, Subscription)>,
    change: Option<Task<()>>,
    /// The "use your own bot" part is unfolded.
    own_bot: bool,
}
impl DiscordLinks {
    /// The token field needs a window, which menu rendering does not have.
    pub(super) fn menu_opened(&mut self, window: &mut Window, cx: &mut Context<Shell>) {
        self.menu_closed();
        let input = cx.new(|cx| TextInput::password("Bot token", window, cx));
        let submitted = cx.subscribe(&input, |this, _, _: &Submitted, cx| {
            this.connect_discord_bot(cx);
        });
        self.token = Some((input, submitted));
    }
    /// Forget the typed token and any code with the menu.
    pub(super) fn menu_closed(&mut self) {
        self.watching = None;
        self.token = None;
        self.own_bot = false;
        for view in self.views.values_mut() {
            if let Loadable::Ready(view) = view {
                view.pairing = None;
            }
        }
    }
    /// A refresh carries no code, so it keeps the one on screen until it has
    /// been used.
    fn receive(&mut self, intern: &str, result: Result<View, String>) {
        let current = self.views.entry(intern.to_owned()).or_default();
        *current = match result {
            Ok(mut view) => {
                if view.pairing.is_none() && view.member.is_none() {
                    view.pairing = current.ready().and_then(|view| view.pairing.clone());
                }
                Loadable::Ready(view)
            }
            Err(_) if current.ready().is_some() => return,
            Err(error) => Loadable::Error(error),
        };
    }
}
fn parse(result: Result<serde_json::Value, String>) -> Result<View, String> {
    result.and_then(|data| serde_json::from_value(data).map_err(|e| e.to_string()))
}

impl Shell {
    /// Load `intern`'s settings, and again every few seconds while its menu
    /// is open.
    fn watch_discord(&mut self, intern: &str, cx: &mut Context<Self>) {
        if self
            .discord_links
            .watching
            .as_ref()
            .is_some_and(|(id, _)| id == intern)
        {
            return;
        }
        let entry = self
            .discord_links
            .views
            .entry(intern.to_owned())
            .or_default();
        if entry.ready().is_none() {
            *entry = Loadable::Loading;
        }
        self.load_discord(intern.to_owned(), cx);
    }
    fn load_discord(&mut self, intern: String, cx: &mut Context<Self>) {
        let id = intern.clone();
        let load = self.spawn_intern_link_rpc(
            methods::DISCORD_INTERN,
            serde_json::json!({}),
            "Discord settings are unavailable. Try again.".into(),
            cx,
            move |this, result, _| {
                // An answer asked for before a change would undo it on screen.
                if this.discord_links.change.is_none() {
                    this.discord_links.receive(&id, parse(result));
                }
            },
        );
        let id = intern.clone();
        let task = cx.spawn(async move |this, cx| {
            load.await;
            cx.background_executor().timer(REFRESH).await;
            let _ = this.update(cx, |this, cx| {
                let open = this
                    .intern_ui
                    .menu
                    .as_open()
                    .is_some_and(|(_, open, _)| *open == id);
                if open {
                    this.load_discord(id, cx);
                }
            });
        });
        self.discord_links.watching = Some((intern, task));
    }
    fn change_discord(&mut self, params: serde_json::Value, cx: &mut Context<Self>) {
        let intern = self
            .intern_ui
            .menu
            .as_open()
            .map(|(_, intern, _)| intern.clone());
        let Some(intern) = intern.filter(|_| self.discord_links.change.is_none()) else {
            return;
        };
        let connecting = params["action"] == "connect";
        let task = self.spawn_intern_link_rpc(
            methods::DISCORD_INTERN_CHANGE,
            params,
            "Discord settings are unavailable. Try again.".into(),
            cx,
            move |this, result, cx| {
                this.discord_links.change = None;
                match parse(result) {
                    Ok(mut view) => {
                        if let Some(url) = view.url.take() {
                            match connect_url(&url) {
                                Some(url) => cx.open_url(url),
                                None => this.show_notice(
                                    crate::toast::ToastKind::Error,
                                    "Discord settings are unavailable. Try again.".to_owned(),
                                    cx,
                                ),
                            }
                        }
                        if connecting && let Some((input, _)) = &this.discord_links.token {
                            input.update(cx, |input, cx| input.set_value(String::new(), cx));
                        }
                        this.discord_links
                            .views
                            .insert(intern, Loadable::Ready(view));
                    }
                    Err(error) => this.show_notice(crate::toast::ToastKind::Error, error, cx),
                }
            },
        );
        self.discord_links.change = Some(task);
        cx.notify();
    }
    fn connect_discord_bot(&mut self, cx: &mut Context<Self>) {
        let token = self
            .discord_links
            .token
            .as_ref()
            .map(|(input, _)| input.read(cx).value(cx).trim().to_owned())
            .unwrap_or_default();
        if !token.is_empty() {
            self.change_discord(
                serde_json::json!({ "action": "connect", "token": token }),
                cx,
            );
        }
    }
    /// Opening the submenu by click puts the caret in the token field.
    pub(super) fn focus_discord_token(&mut self, cx: &mut Context<Self>) {
        // Folded away behind the shared bot, the field must not take keys.
        let folded = !self.discord_links.own_bot
            && self.discord_links.views.values().any(|view| {
                view.ready()
                    .is_some_and(|view| view.shared.is_some() && view.bot.is_none())
            });
        if let Some((input, _)) = self.discord_links.token.as_ref().filter(|_| !folded) {
            input.update(cx, |input, cx| input.focus(cx));
        }
    }

    /// The Intern menu's Discord row and, when open, its submenu.
    pub(super) fn render_discord_trigger(
        &mut self,
        intern: &str,
        open: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.watch_discord(intern, cx);
        let status = self
            .discord_links
            .views
            .get(intern)
            .and_then(|view| view.ready())
            .map(View::status_label);
        let submenu = open.then(|| self.render_discord_submenu(intern, theme, cx));
        self.render_submenu_trigger(
            Trigger {
                host: SubmenuHost::Intern,
                key: INTERN_MENU_ROW_DISCORD,
                id: "intern-menu-discord",
                chat_id: intern.to_owned(),
                glyph: icons::CHAT_ROUND_LINE,
                label: "Discord".into(),
                status: status.map(Into::into),
                open,
                width: WIDTH,
                on_pin: Some(|this, _, cx| this.focus_discord_token(cx)),
            },
            submenu,
            theme,
            cx,
        )
    }
    fn render_discord_submenu(
        &mut self,
        intern: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let note = |text: String| {
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(crate::typography::text_sm())
                .text_color(theme.text_muted)
                .child(SharedString::from(text))
        };
        let busy = self.discord_links.change.is_some();
        let row = |key: &'static str, glyph: &'static str, label: &str| {
            popover::menu_row(theme, false, format!("discord-{key}-{intern}"))
                .id(key)
                .opacity(if busy { 0.5 } else { 1.0 })
                .child(icon(glyph).size(px(16.0)).text_color(theme.text_muted))
                .child(div().flex_1().child(SharedString::from(label.to_owned())))
        };
        let view = self
            .discord_links
            .views
            .get(intern)
            .cloned()
            .unwrap_or_default();
        let mut card = popover::popover_card(theme)
            .w(px(WIDTH))
            .relative()
            .flex()
            .flex_col()
            .gap(px(2.0))
            // Working inside the submenu (the token field) keeps it open.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.submenu(SubmenuHost::Intern).pinned = true),
            );
        let view = match view {
            Loadable::Idle | Loadable::Loading => {
                return self.measure_submenu_bounds(
                    SubmenuHost::Intern,
                    card.child(note("Loading…".into())),
                    cx,
                );
            }
            Loadable::Error(error) => {
                return self.measure_submenu_bounds(
                    SubmenuHost::Intern,
                    card.child(note(error)),
                    cx,
                );
            }
            Loadable::Ready(view) => view,
        };
        let connected = view.bot.is_some();
        if let Some(shared) = &view.shared {
            card = card.child(popover::menu_heading(theme, "Discord"));
            if let Some(pending) = &shared.pending {
                let answer = |key: &'static str, glyph, label: &str, accept: bool| {
                    let id = pending.id.clone();
                    row(key, glyph, label).on_click(cx.listener(move |this, _, _, cx| {
                        this.change_discord(
                            serde_json::json!({ "action": "confirm", "pendingId": id, "accept": accept }),
                            cx,
                        )
                    }))
                };
                card = card
                    .child(note(pending.question()))
                    .child(answer("confirm", icons::CHECK, "Connect", true))
                    .child(answer("decline", icons::CLOSE_CIRCLE, "Cancel", false));
            } else {
                let tag = shared.servers.iter().find_map(|server| server.tag.clone());
                card = card.child(note(match (&tag, shared.servers.is_empty()) {
                    (Some(tag), _) => {
                        format!("Tag @{tag} in a channel and it answers in a thread.")
                    }
                    (None, false) => "Choose where people can tag this Intern.".into(),
                    (None, true) => {
                        "Tag this Intern by name in your Discord server and it answers there."
                            .into()
                    }
                }));
                for server in &shared.servers {
                    let on = server.tag.is_some();
                    let guild = server.id.clone();
                    card = card.child(
                        popover::menu_row(theme, on, format!("discord-server-{}", server.id))
                            .id(SharedString::from(format!("discord-server-{}", server.id)))
                            .opacity(if busy { 0.5 } else { 1.0 })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(SharedString::from(server.name.clone())),
                            )
                            .when(on, |row| {
                                row.child(
                                    icon(icons::CHECK).size(px(16.0)).text_color(theme.text_muted),
                                )
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_discord(
                                    serde_json::json!({ "action": "place", "guildId": guild, "on": !on }),
                                    cx,
                                )
                            })),
                    );
                }
                let begin = |key: &'static str, label: &str, install: bool| {
                    row(key, icons::ARROW_UP_RIGHT, label).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.change_discord(
                                serde_json::json!({ "action": "begin", "install": install }),
                                cx,
                            )
                        },
                    ))
                };
                if view.member.is_none() && !shared.servers.is_empty() {
                    card = card.child(begin("identify", "Connect my Discord account", false));
                }
                card = card.child(begin(
                    "install",
                    if shared.servers.is_empty() {
                        "Connect Discord"
                    } else {
                        "Add another server"
                    },
                    true,
                ));
                if let Some(member) = view.member.as_ref().filter(|_| !connected) {
                    card = card
                        .child(note(format!("Linked to you as {member}.")))
                        .child(
                            row("unpair", icons::CLOSE_CIRCLE, "Unlink my Discord account")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.change_discord(
                                        serde_json::json!({ "action": "unpair" }),
                                        cx,
                                    )
                                })),
                        );
                }
            }
            card = card.child(popover::menu_separator());
            if !connected && !self.discord_links.own_bot {
                let own = row("own", icons::PLUS, "Use your own bot…").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.discord_links.own_bot = true;
                        this.focus_discord_token(cx);
                        cx.notify();
                    },
                ));
                return self.measure_submenu_bounds(SubmenuHost::Intern, card.child(own), cx);
            }
        }
        let problem = view.bot.as_ref().and_then(Bot::problem);
        if let Some(bot) = &view.bot {
            card = card.child(popover::menu_heading(
                theme,
                &format!("{} · {}", bot.name, bot.status_label()),
            ));
        }
        let reconnecting = view.bot.is_some() && self.discord_links.own_bot;
        if view.bot.is_none() || problem.is_some() || reconnecting {
            card = card
                .child(note(problem.map_or_else(
                    || {
                        if reconnecting {
                            "Paste this bot's token to reconnect without losing pending work."
                                .into()
                        } else {
                            "Give this Intern its own Discord bot: create one, then copy its token from the Bot page."
                                .into()
                        }
                    },
                    str::to_owned,
                )))
                .child(
                    row("portal", icons::ARROW_UP_RIGHT, "Open Discord's developer page")
                        .on_click(|_, _, cx| cx.open_url(DEVELOPER_PORTAL)),
                )
                .children(self.discord_links.token.as_ref().map(|(input, _)| {
                    div()
                        .mx(px(8.0))
                        .my(px(4.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme.border)
                        .child(input.clone())
                }))
                .child(
                    row(
                        "connect",
                        icons::PLUS,
                        if reconnecting {
                            "Reconnect bot"
                        } else {
                            "Connect bot"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.connect_discord_bot(cx))),
                );
        }
        if let Some(bot) = view.bot.filter(|_| problem.is_none()) {
            let invite = bot.invite_url.clone();
            card = card
                .child(
                    row("invite", icons::ARROW_UP_RIGHT, "Add to a server")
                        .on_click(move |_, _, cx| cx.open_url(&invite)),
                )
                .map(|card| match (&view.member, view.pairing) {
                    (Some(member), _) => card
                        .child(note(format!("Linked to you as {member}.")))
                        .child(
                            row("unpair", icons::CLOSE_CIRCLE, "Unlink my Discord account")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.change_discord(
                                        serde_json::json!({ "action": "unpair" }),
                                        cx,
                                    )
                                })),
                        ),
                    (None, Some(Pairing { code })) => card
                        .child(note(format!(
                            "Send this code to {} in a direct message within 10 minutes:",
                            bot.name
                        )))
                        .child(row("copy", icons::COPY, &code).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                                this.show_notice(
                                    crate::toast::ToastKind::Success,
                                    "Code copied".to_owned(),
                                    cx,
                                );
                            },
                        ))),
                    (None, None) => card
                        .child(note(
                            "Only linked Zuse accounts can ask it for work. Add it to a server you're in, then link yours."
                                .into(),
                        ))
                        .child(
                            row("pair", icons::PLUS, "Link my Discord account").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.change_discord(
                                        serde_json::json!({ "action": "pair" }),
                                        cx,
                                    )
                                }),
                            ),
                        ),
                })
                .when(!bot.reads_threads && !reconnecting, |card| {
                    card.child(note(
                        "This bot only sees messages that mention it. Turn on Message Content Intent on its Bot page, then reconnect it, to reply without a mention."
                            .into(),
                    ))
                    .child(
                        row("reconnect", icons::REFRESH, "Reconnect bot…").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.discord_links.own_bot = true;
                                this.focus_discord_token(cx);
                                cx.notify();
                            },
                        )),
                    )
                });
        }
        if connected {
            card = card.child(popover::menu_separator()).child(
                row("disconnect", icons::CLOSE_CIRCLE, "Disconnect bot").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.change_discord(serde_json::json!({ "action": "disconnect" }), cx)
                    },
                )),
            );
        }
        self.measure_submenu_bounds(SubmenuHost::Intern, card, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(member: Option<&str>, code: Option<&str>) -> View {
        View {
            bot: None,
            shared: None,
            url: None,
            member: member.map(Into::into),
            pairing: code.map(|code| Pairing { code: code.into() }),
        }
    }
    #[test]
    fn a_code_stays_on_screen_until_it_is_used() {
        let mut links = DiscordLinks::default();
        links.receive("z", Ok(view(None, Some("ZUSE-1"))));
        links.receive("z", Ok(view(None, None)));
        links.receive("z", Err("offline".into()));
        assert_eq!(
            links.views["z"],
            Loadable::Ready(view(None, Some("ZUSE-1")))
        );
        links.receive("z", Ok(view(Some("ada"), None)));
        assert_eq!(links.views["z"], Loadable::Ready(view(Some("ada"), None)));
    }
    #[test]
    fn the_shared_bot_shows_where_the_intern_can_be_tagged() {
        let view = |shared: serde_json::Value| {
            parse(Ok(
                serde_json::json!({"bot":null,"member":null,"shared":shared}),
            ))
            .unwrap()
        };
        assert_eq!(
            view(serde_json::Value::Null).status_label(),
            "Not connected"
        );
        let server = |tag: serde_json::Value| serde_json::json!({"id":"5","name":"Work","tag":tag});
        let off =
            view(serde_json::json!({"servers":[server(serde_json::Value::Null)],"pending":null}));
        assert_eq!(off.status_label(), "Not connected");
        let on = view(serde_json::json!({"servers":[server("Scout".into())],"pending":null}));
        assert_eq!(on.status_label(), "On");
        let asked = view(
            serde_json::json!({"servers":[],"pending":{"id":"p","user":"Ada","server":"Work"}}),
        );
        assert_eq!(asked.status_label(), "Confirm");
    }
    #[test]
    fn only_the_cloud_sign_in_page_opens() {
        assert!(connect_url("https://cloud.test/discord/oauth/start?state=s").is_some());
        assert!(connect_url("http://cloud.test/discord/oauth/start").is_none());
        assert!(connect_url("https://cloud.test/elsewhere").is_none());
    }
}
