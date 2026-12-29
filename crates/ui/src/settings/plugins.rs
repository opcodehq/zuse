//! Account and hosted connections, backed by the engine's shared authority.
//!
//! One [`PluginsCard`] per app (see [`PluginsCard::shared`]) owns the account
//! stream, the plugin snapshot and every plugin request. Settings → Plugins
//! renders it as the installed list; [`PluginsPage`] renders the same entity
//! as the browse catalog in the main area.
use crate::localization::message as tr;
use crate::{
    composer::ComposerInput,
    popover,
    settings::{managed, widgets},
    state::AppState,
    theme::Theme,
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Global, SharedString, Subscription, Task, Window,
    div, prelude::*, px,
};
use serde_json::{Value, json};
use zuse_engine::account::AccountStatus;
use zuse_i18n::messages as msg;
use zuse_protocol::managed_policy::Capability;
use zuse_rpc::methods;
use zuse_viewport::plugin_setup::{PluginSetup, SetupColors, SetupEvent, SetupTarget};
use zuse_viewport::privacy::SensitiveText;

#[path = "catalog_ui.rs"]
pub(crate) mod catalog_ui;

gpui::actions!(
    zuse_plugins,
    [
        /// Show the plugin catalog page in the main area.
        OpenPluginsPage,
        /// Leave the plugin catalog page (back to the previous view).
        ClosePluginsPage
    ]
);

/// The plugin Workspace (Personal / organization) picker. Organization
/// features are hidden for now; the selection logic stays for their return.
const SHOW_PLUGIN_WORKSPACES: bool = false;

pub struct PluginsCard {
    state: Entity<AppState>,
    account_only: bool,
    content_revoked: bool,
    /// The browse page's search.
    search: Entity<ComposerInput>,
    /// Settings → Plugins' search over connected plugins.
    installed_search: Entity<ComposerInput>,
    /// The browse page shows only connected plugins ("Connected" tab).
    connected_only: bool,
    browse_page: usize,
    browse_query: String,
    browse_selected: Option<String>,
    detail_menu: zuse_viewport::plugin_detail::Menu,
    add_menu_open: bool,
    /// When the Add menu last closed from an outside press, so the trigger's
    /// own click doesn't reopen it.
    add_menu_closed: Option<std::time::Instant>,
    _search: Subscription,
    _installed_search: Subscription,
    account: AccountStatus,
    account_loaded: bool,
    account_watch_error: Option<String>,
    account_view: Option<Entity<zuse_viewport::account_settings::AccountCard>>,
    account_view_events: Option<Subscription>,
    plugins: zuse_protocol::plugin_state::PluginState,
    /// The sign-in attempt whose browser page was already opened, so polling
    /// the same attempt never opens another tab.
    opened_attempt: Option<String>,
    error: Option<String>,
    epoch: u64,
    busy: bool,
    watch: Option<Task<()>>,
    action: Option<Task<()>>,
    poll: Option<Task<()>>,
    setup: Option<Entity<PluginSetup>>,
    setup_events: Option<Subscription>,
    /// "Import from this computer": servers found in local agent apps.
    import: Option<LocalImport>,
    /// Add-server requests waiting for the single-flight plugin pipeline.
    import_queue: std::collections::VecDeque<Value>,
    /// The request in flight came from the import queue, and how many of
    /// those failed, so callers report what was actually added.
    import_inflight: bool,
    import_failed: usize,
    import_task: Option<Task<()>>,
    /// Review fixtures seed the account and snapshot without an engine.
    fixture: bool,
    native_panels: Option<(
        Entity<zuse_viewport::cloud_repositories::RepositoryPanel>,
        Entity<zuse_viewport::slack_settings::SlackPanel>,
    )>,
    discord: DiscordConnectorState,
    _state: Subscription,
}

#[derive(Default)]
struct DiscordConnectorState {
    loaded: bool,
    available: bool,
    can_install: bool,
    member: Option<String>,
    servers: Vec<(String, String)>,
    pending: Vec<(String, String, Option<String>)>,
    busy: bool,
    notice: Option<String>,
    error: Option<String>,
    task: Option<Task<()>>,
}

/// The local MCP import panel. Detected servers may carry env secrets, so the
/// panel only ever renders names, sources, commands and env key counts.
struct LocalImport {
    servers: Vec<zuse_protocol::plugin_setup::DetectedServer>,
    selected: std::collections::BTreeSet<usize>,
    loading: bool,
    error: Option<String>,
    /// Set once requests are queued: (queued, skipped by validation).
    submitted: Option<(usize, usize)>,
}

/// Longer than the engine's own bounds for one list (two 60 s HTTP calls).
const PLUGIN_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(150);
fn plugin_timeout_message() -> String {
    format!(
        "The plugin request did not finish within {} seconds. Refresh to try again.",
        PLUGIN_REQUEST_TIMEOUT.as_secs()
    )
}

struct SharedPlugins(Entity<PluginsCard>);
impl Global for SharedPlugins {}

impl PluginsCard {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |this: &mut Self, _, cx| {
            if this.fixture {
                return;
            }
            this.sync_content_access(cx);
            if this.state.read(cx).engine().is_none() {
                this.watch = None;
                this.action = None;
                this.busy = false;
                this.epoch = this.epoch.wrapping_add(1);
                this.setup = None;
                this.setup_events = None;
                this.account = AccountStatus::default();
                this.account_loaded = false;
                this.account_watch_error = None;
                this.plugins = Default::default();
            } else if this.watch.is_none() {
                this.attach(cx);
            }
        });
        let search = cx.new(|cx| {
            ComposerInput::new("Search plugins", cx)
                .with_single_line()
                .with_tab_stop()
        });
        let installed_search = cx.new(|cx| {
            ComposerInput::new("Search", cx)
                .with_single_line()
                .with_tab_stop()
        });
        let search_events = cx.observe(&search, |_: &mut Self, _, cx| cx.notify());
        let installed_events = cx.observe(&installed_search, |_: &mut Self, _, cx| cx.notify());
        let mut card = Self {
            state,
            account_only: false,
            content_revoked: false,
            search,
            installed_search,
            connected_only: false,
            browse_page: 0,
            browse_query: String::new(),
            browse_selected: None,
            detail_menu: Default::default(),
            add_menu_open: false,
            add_menu_closed: None,
            _search: search_events,
            _installed_search: installed_events,
            account: AccountStatus::default(),
            account_loaded: false,
            account_watch_error: None,
            account_view: None,
            account_view_events: None,
            plugins: Default::default(),
            opened_attempt: None,
            error: None,
            epoch: 0,
            busy: false,
            watch: None,
            action: None,
            poll: None,
            setup: None,
            setup_events: None,
            import: None,
            import_queue: Default::default(),
            import_inflight: false,
            import_failed: 0,
            import_task: None,
            fixture: false,
            native_panels: None,
            discord: DiscordConnectorState::default(),
            _state: subscription,
        };
        card.attach(cx);
        card
    }
    pub fn set_native_panels(
        &mut self,
        panels: Option<(
            Entity<zuse_viewport::cloud_repositories::RepositoryPanel>,
            Entity<zuse_viewport::slack_settings::SlackPanel>,
        )>,
    ) {
        self.native_panels = panels;
    }
    fn native_connected(&self, id: &str, cx: &App) -> bool {
        match id {
            "slack" => self
                .native_panels
                .as_ref()
                .is_some_and(|(_, slack)| slack.read(cx).summary().connections > 0),
            "discord" => !self.discord.servers.is_empty(),
            "github" => self
                .native_panels
                .as_ref()
                .is_some_and(|(repos, _)| repos.read(cx).setup_checklist_status().github_connected),
            _ => false,
        }
    }
    fn load_discord(&mut self, cx: &mut Context<Self>) {
        if self.discord.busy || self.fixture {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        self.discord.busy = true;
        self.discord.error = None;
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(zuse_rpc::methods::DISCORD_CONNECTIONS, json!({}))
                .await
                .map_err(|e| e.to_string())
        });
        self.discord.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.discord.busy = false;
                this.discord.loaded = true;
                match result {
                    Ok(value) => this.apply_discord_view(&value["data"]),
                    Err(err) => this.discord.error = Some(err),
                }
                cx.notify();
            });
        }));
    }
    fn apply_discord_view(&mut self, data: &Value) {
        self.discord.available = data["available"].as_bool().unwrap_or(false);
        self.discord.can_install = data["canInstall"].as_bool().unwrap_or(false);
        self.discord.member = data["member"].as_str().map(str::to_owned);
        self.discord.servers = data["servers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                Some((
                    row["guildId"].as_str()?.to_owned(),
                    row["guildName"].as_str()?.to_owned(),
                ))
            })
            .collect();
        self.discord.pending = data["pending"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                Some((
                    row["pendingId"].as_str()?.to_owned(),
                    row["userName"].as_str()?.to_owned(),
                    row["guildName"].as_str().map(str::to_owned),
                ))
            })
            .collect();
        self.discord.error = None;
    }
    fn connect_discord(&mut self, cx: &mut Context<Self>) {
        if self.discord.busy {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let install = self.discord.can_install;
        self.discord.busy = true;
        self.discord.error = None;
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    zuse_rpc::methods::DISCORD_CONNECT,
                    json!({ "install": install }),
                )
                .await
                .map_err(|e| e.to_string())
        });
        self.discord.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.discord.busy = false;
                match result {
                    Ok(value) => {
                        if let Some(url) = value["data"]["url"].as_str() {
                            cx.open_url(url);
                            this.discord.notice = Some(
                                "Finish installing Zuse in Discord, then click Refresh to confirm."
                                    .into(),
                            );
                        } else {
                            this.discord.error =
                                Some("Discord did not return an authorization link.".into());
                        }
                    }
                    Err(err) => this.discord.error = Some(err),
                }
                cx.notify();
            });
        }));
    }
    fn confirm_discord(&mut self, pending_id: String, accept: bool, cx: &mut Context<Self>) {
        if self.discord.busy {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        self.discord.busy = true;
        self.discord.error = None;
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    zuse_rpc::methods::DISCORD_CONFIRM,
                    json!({ "pendingId": pending_id, "accept": accept }),
                )
                .await
                .map_err(|e| e.to_string())
        });
        self.discord.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.discord.busy = false;
                this.discord.notice = None;
                match result {
                    Ok(value) => this.apply_discord_view(&value["data"]),
                    Err(err) => this.discord.error = Some(err),
                }
                cx.notify();
            });
        }));
    }
    fn disconnect_discord(&mut self, guild_id: String, cx: &mut Context<Self>) {
        if self.discord.busy {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        self.discord.busy = true;
        self.discord.error = None;
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    zuse_rpc::methods::DISCORD_DISCONNECT,
                    json!({ "guildId": guild_id }),
                )
                .await
                .map_err(|e| e.to_string())
        });
        self.discord.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.discord.busy = false;
                match result {
                    Ok(value) => this.apply_discord_view(&value["data"]),
                    Err(err) => this.discord.error = Some(err),
                }
                cx.notify();
            });
        }));
    }
    fn render_discord_connector(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if !self.discord.loaded && !self.discord.busy {
            self.load_discord(cx);
        }
        let mut stack = div().flex().flex_col().gap(px(16.));
        stack = stack.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child("Discord"),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.text_muted)
                                .child("Install the Zuse Discord OAuth app in your server to start and follow cloud tasks."),
                        ),
                )
                .child(
                    div()
                        .id("discord-connector-refresh")
                        .cursor_pointer()
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(theme.border)
                        .text_xs()
                        .text_color(theme.text)
                        .hover(|s| s.bg(theme.surface_raised_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.load_discord(cx)))
                        .child(if self.discord.busy { "Refreshing…" } else { "Refresh" }),
                ),
        );
        if !self.discord.pending.is_empty() {
            let mut rows = div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface);
            for (idx, (pending_id, user_name, guild_name)) in
                self.discord.pending.clone().into_iter().enumerate()
            {
                let title = match guild_name {
                    Some(guild) => format!("Confirm {user_name} in {guild}"),
                    None => format!("Confirm {user_name}"),
                };
                let decline_id = pending_id.clone();
                let accept_id = pending_id;
                rows = rows.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(14.))
                        .py(px(10.))
                        .when(idx > 0, |d| d.border_t_1().border_color(theme.border))
                        .child(div().text_sm().text_color(theme.text).child(title))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id(SharedString::from(format!("discord-decline-{idx}")))
                                        .cursor_pointer()
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_xs()
                                        .text_color(theme.text_muted)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_discord(decline_id.clone(), false, cx);
                                        }))
                                        .child("Decline"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("discord-confirm-{idx}")))
                                        .cursor_pointer()
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(6.))
                                        .bg(theme.accent)
                                        .text_xs()
                                        .text_color(gpui::white())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_discord(accept_id.clone(), true, cx);
                                        }))
                                        .child("Confirm"),
                                ),
                        ),
                );
            }
            stack = stack.child(rows);
        }
        if !self.discord.servers.is_empty() {
            let mut rows = div()
                .flex()
                .flex_col()
                .rounded(px(10.))
                .border_1()
                .border_color(theme.border)
                .bg(theme.surface);
            for (idx, (guild_id, guild_name)) in
                self.discord.servers.clone().into_iter().enumerate()
            {
                let can_install = self.discord.can_install;
                let sub = self
                    .discord
                    .member
                    .as_ref()
                    .map(|m| format!("Linked as {m}"))
                    .unwrap_or_else(|| "Discord server connected".into());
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
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text)
                                        .child(guild_name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.text_muted)
                                        .child(SensitiveText::new(sub)),
                                ),
                        )
                        .when(can_install, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("discord-disconnect-{idx}")))
                                    .cursor_pointer()
                                    .px(px(10.))
                                    .py(px(4.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .text_color(theme.text)
                                    .hover(|s| s.bg(theme.surface_raised_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.disconnect_discord(guild_id.clone(), cx);
                                    }))
                                    .child("Disconnect"),
                            )
                        }),
                );
            }
            stack = stack.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_muted)
                            .child(format!(
                                "Connected servers ({})",
                                self.discord.servers.len()
                            )),
                    )
                    .child(rows),
            );
        }
        let connect_label = if self.discord.can_install {
            if self.discord.servers.is_empty() {
                "Connect Discord"
            } else {
                "Add another server"
            }
        } else {
            "Link Discord account"
        };
        stack =
            stack.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.surface)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text)
                                    .child(connect_label),
                            )
                            .child(div().text_xs().text_color(theme.text_muted).child(
                                SensitiveText::new(self.discord.notice.clone().unwrap_or_else(
                                    || "Opens Discord OAuth in your browser.".into(),
                                )),
                            )),
                    )
                    .child(
                        div()
                            .id("discord-connector-install")
                            .cursor_pointer()
                            .px(px(12.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .bg(theme.accent)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .on_click(cx.listener(|this, _, _, cx| this.connect_discord(cx)))
                            .child(connect_label),
                    ),
            );
        if let Some(error) = &self.discord.error {
            stack = stack.child(
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(SensitiveText::new(error.clone())),
            );
        }
        stack.into_any_element()
    }
    /// The app's one plugins entity, shared by Settings and the browse page
    /// so a connection made on one shows on the other without a reload.
    pub fn shared(state: Entity<AppState>, cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<SharedPlugins>() {
            return shared.0.clone();
        }
        let card = cx.new(|cx| Self::new(state, cx));
        cx.set_global(SharedPlugins(card.clone()));
        card
    }
    /// The app's plugins entity, if something already made it.
    pub fn existing(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<SharedPlugins>()
            .map(|shared| shared.0.clone())
    }
    pub fn account(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut card = Self::new(state, cx);
        card.account_only = true;
        card
    }
    fn sync_content_access(&mut self, cx: &mut Context<Self>) {
        let revoked = self.state.read(cx).workspace_content_revoked;
        if revoked == self.content_revoked {
            return;
        }
        self.content_revoked = revoked;
        if self.account_only {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.plugins = Default::default();
        self.action = None;
        self.poll = None;
        self.busy = false;
        self.setup = None;
        self.setup_events = None;
        self.import = None;
        self.import_queue.clear();
        self.import_task = None;
        self.browse_selected = None;
        self.browse_query.clear();
        self.browse_page = 0;
        self.detail_menu = Default::default();
        self.add_menu_open = false;
        self.search.update(cx, |input, cx| input.set_text("", cx));
        self.installed_search
            .update(cx, |input, cx| input.set_text("", cx));
        if revoked {
            self.error = Some(
                "You no longer have access to this workspace. Your personal settings are still here."
                    .into(),
            );
        } else {
            self.error = None;
            if self.account.user.is_some() {
                self.request(methods::PLUGINS, json!({"action":"list"}), cx);
            }
        }
        cx.notify();
    }
    fn attach(&mut self, cx: &mut Context<Self>) {
        if !zuse_viewport::cloud_gate::enabled() {
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                let stream = engine
                    .client()
                    .subscribe_scoped(methods::CLOUD_ACCOUNT_STATUS, json!({}))
                    .await;
                if let Ok(mut stream) = stream {
                    while let Some(value) = stream.recv().await {
                        let Ok(account) = serde_json::from_value::<AccountStatus>(value) else {
                            break;
                        };
                        if this
                            .update(cx, |card, cx| {
                                let changed = card.account.user.as_ref().map(|u| &u.id)
                                    != account.user.as_ref().map(|u| &u.id);
                                card.account = account;
                                card.account_loaded = true;
                                card.account_watch_error = None;
                                if changed {
                                    card.error = None;
                                    card.browse_selected = None;
                                    card.browse_page = 0;
                                    card.detail_menu = Default::default();
                                    card.setup = None;
                                    card.setup_events = None;
                                    card.epoch = card.epoch.wrapping_add(1);
                                    card.plugins = Default::default();
                                    card.action = None;
                                    card.busy = false;
                                    if card.account.user.is_some() && !card.account_only {
                                        card.request(
                                            methods::PLUGINS,
                                            json!({"action":"list"}),
                                            cx,
                                        );
                                    }
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if this
                    .update(cx, |card, cx| {
                        card.account_watch_error =
                            Some("Account session unavailable. Reconnecting…".into());
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        }));
    }
    /// Closes an open plugin detail view, returning `true` if one was open.
    pub(crate) fn close_detail(&mut self, cx: &mut Context<Self>) -> bool {
        if self.browse_selected.is_none() {
            return false;
        }
        self.setup = None;
        self.setup_events = None;
        self.browse_selected = None;
        self.detail_menu = Default::default();
        cx.notify();
        true
    }

    pub(crate) fn detail_open(cx: &App) -> bool {
        cx.try_global::<SharedPlugins>()
            .is_some_and(|shared| shared.0.read(cx).browse_selected.is_some())
    }

    /// Opens the inline API-key form to reconnect an existing connection in place.
    fn open_setup_reconnect(
        &mut self,
        definition: zuse_protocol::plugins::PluginDefinition,
        connection_id: String,
        tenant: String,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.active_attempt() {
            self.error = Some("Finish or cancel the current plugin sign-in first.".into());
            cx.notify();
            return;
        }
        if self.busy || self.account.user.is_none() {
            return;
        }
        let expected = tenant.clone();
        let epoch = self.epoch;
        let theme = Theme::of(cx).for_settings_surface();
        let colors = SetupColors {
            text: theme.text,
            muted: theme.text_muted,
            background: zuse_viewport::palette::rgb(0x191c1a).into(),
            border: theme.border,
            danger: theme.danger,
        };
        let form = cx.new(|cx| {
            let mut form = PluginSetup::new(
                tenant,
                SetupTarget::Catalog(definition),
                zuse_protocol::plugins::PluginReturnTo::Desktop { port: 0 },
                colors,
                window,
                cx,
            );
            form.set_connection_label(label, window, cx);
            form.reconnect_connection_id = Some(connection_id);
            form
        });
        self.setup_events = Some(cx.subscribe(&form, move |this, _, event, cx| {
            match event {
                SetupEvent::Cancel => {
                    this.setup = None;
                    this.setup_events = None;
                }
                SetupEvent::Submit(request) => {
                    if this.busy
                        || this.epoch != epoch
                        || this.account.user.is_none()
                        || !this.plugins.manages(&expected)
                    {
                        return;
                    }
                    this.setup = None;
                    this.setup_events = None;
                    if let Ok(value) = serde_json::to_value(request) {
                        this.request(methods::PLUGINS, value, cx);
                    }
                }
            }
            cx.notify();
        }));
        self.setup = Some(form);
    }

    fn reconnect_connection(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.plugins.row(id).cloned() else {
            return;
        };
        if self.busy || zuse_protocol::plugins::is_local_server(id) {
            return;
        }
        let Some(tenant) = self.plugins.row_tenant(id).map(str::to_owned) else {
            return;
        };
        let definition = zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false)
            .into_iter()
            .find(|p| row["pluginId"] == p.id);
        let label = row["label"]
            .as_str()
            .or_else(|| definition.as_ref().map(|d| d.name.as_str()))
            .unwrap_or("Plugin")
            .to_owned();
        if let Some(definition) = definition.filter(|d| d.api_key_header.is_some()) {
            self.browse_selected = Some(definition.id.clone());
            self.open_setup_reconnect(definition, id.to_owned(), tenant, label, window, cx);
            window.dispatch_action(Box::new(OpenPluginsPage), cx);
            return;
        }
        let plugin_id = row["pluginId"].as_str().unwrap_or_default();
        self.request(
            methods::PLUGINS,
            json!({
                "action": "connect",
                "tenantId": tenant,
                "pluginId": plugin_id,
                "label": label,
                "requestId": uuid::Uuid::new_v4().to_string(),
                "returnTo": {"kind": "desktop", "port": 0},
                "reconnectConnectionId": id
            }),
            cx,
        );
    }

    fn open_setup(&mut self, target: SetupTarget, window: &mut Window, cx: &mut Context<Self>) {
        self.open_setup_in(target, None, window, cx)
    }
    /// `workspace_plugin`: sign in for that workspace plugin (in the
    /// snapshot's workspace) instead of adding a new connection.
    fn open_setup_in(
        &mut self,
        target: SetupTarget,
        workspace_plugin: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.plugins.active_attempt() {
            self.error = Some("Finish or cancel the current plugin sign-in first.".into());
            cx.notify();
            return;
        }
        if self.busy
            || self.account.user.is_none()
            || (workspace_plugin.is_none() && !self.plugins.can_add())
        {
            return;
        }
        // New connections from a workspace view go to Personal.
        let Some(tenant) = (match workspace_plugin {
            Some(_) => self.plugins.tenant(),
            None => self.plugins.connect_tenant(),
        })
        .map(str::to_owned) else {
            return;
        };
        let expected = tenant.clone();
        let signs_in = workspace_plugin.is_some();
        let epoch = self.epoch;
        let theme = Theme::of(cx).for_settings_surface();
        let colors = SetupColors {
            text: theme.text,
            muted: theme.text_muted,
            background: zuse_viewport::palette::rgb(0x191c1a).into(),
            border: theme.border,
            danger: theme.danger,
        };
        let form = cx.new(|cx| {
            let mut form = PluginSetup::new(
                tenant,
                target,
                zuse_protocol::plugins::PluginReturnTo::Desktop { port: 0 },
                colors,
                window,
                cx,
            );
            form.workspace_plugin_id = workspace_plugin;
            let state = self.state.clone();
            form.set_reference_check(
                std::rc::Rc::new(move |reference, cx| {
                    crate::secret_checks::ask(&state, None, reference, cx)
                }),
                cx,
            );
            form
        });
        self.setup_events = Some(cx.subscribe(&form, move |this, _, event, cx| {
            match event {
                SetupEvent::Cancel => {
                    this.setup = None;
                    this.setup_events = None;
                }
                SetupEvent::Submit(request) => {
                    if this.busy
                        || this.epoch != epoch
                        || this.account.user.is_none()
                        || (this.plugins.connect_tenant() != Some(expected.as_str())
                            && this.plugins.tenant() != Some(expected.as_str()))
                        || (!signs_in && !this.plugins.can_add())
                    {
                        return;
                    }
                    this.setup = None;
                    this.setup_events = None;
                    if let Ok(value) = serde_json::to_value(request) {
                        this.request(methods::PLUGINS, value, cx);
                    }
                }
            }
            cx.notify();
        }));
        self.setup = Some(form);
        cx.notify();
    }
    fn ask_removal(
        &mut self,
        kind: zuse_protocol::plugin_state::Removal,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).engine().is_none() {
            return;
        }
        if let Err(error) = self.plugins.ask_removal(kind, id) {
            self.error = Some(error.into());
        }
        cx.notify();
    }
    fn confirm_removal(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).engine().is_none() {
            return;
        }
        match self.plugins.confirm_removal() {
            Ok(request) => self.request(methods::PLUGINS, request, cx),
            Err(error) => self.error = Some(error.into()),
        }
        cx.notify();
    }
    /// Opens the provider's sign-in page once for each new pending attempt.
    fn open_new_attempt(&mut self, cx: &mut Context<Self>) {
        let fixture_origin = (std::env::var("ZUSE_ALLOW_LOOPBACK_ACCOUNT_HTTP").as_deref()
            == Ok("1"))
        .then(|| std::env::var("ZUSE_LOCAL_DIRECTORY_ORIGIN").ok())
        .flatten();
        if let Some((id, url)) = attempt_to_open(
            &self.plugins.attempt,
            self.opened_attempt.as_deref(),
            fixture_origin.as_deref(),
        ) {
            self.opened_attempt = Some(id);
            cx.open_url(&url);
        }
    }

    fn request(&mut self, method: &'static str, params: Value, cx: &mut Context<Self>) {
        if self.state.read(cx).workspace_content_revoked
            && matches!(method, methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE)
        {
            return;
        }
        if self.busy || self.account_watch_error.is_some() {
            return;
        }
        let state = self.state.read(cx);
        let Some(engine) = state.engine().cloned() else {
            return;
        };
        if let Some(refusal) = crate::secret_checks::refusal(state, None, &params, cx) {
            self.error = Some(refusal);
            cx.notify();
            return;
        }
        let params = if method == methods::CLOUD_ACCOUNT_SIGN_IN {
            engine.account_sign_in_params()
        } else if matches!(method, methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE) {
            let prepared = if method == methods::SELECT_PLUGIN_WORKSPACE {
                self.plugins.begin_workspace_selection(params)
            } else {
                self.plugins.begin(params)
            };
            match prepared {
                Ok(request) => request,
                Err(error) => {
                    self.error = Some(error.into());
                    cx.notify();
                    return;
                }
            }
        } else {
            params
        };
        self.setup = None;
        self.setup_events = None;
        self.busy = true;
        self.error = None;
        let epoch = self.epoch;
        self.action = Some(cx.spawn(async move |this, cx| {
            let plugin = matches!(method, methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE);
            let call = engine.client().call(method, params);
            // A plugin read can never leave the page "busy" forever: past the
            // engine's own HTTP bounds the reply is abandoned and reported.
            let result = if plugin {
                let timer = cx.background_executor().timer(PLUGIN_REQUEST_TIMEOUT);
                match futures::future::select(std::pin::pin!(call), timer).await {
                    futures::future::Either::Left((result, _)) => {
                        result.map_err(|error| error.to_string())
                    }
                    futures::future::Either::Right(_) => Err(plugin_timeout_message()),
                }
            } else {
                call.await.map_err(|error| error.to_string())
            };
            if plugin && let Err(error) = &result {
                tracing::warn!(method, "plugin request failed: {error}");
            }
            let _ = this.update(cx, |card, cx| {
                if card.epoch != epoch {
                    return;
                }
                card.busy = false;
                match result {
                    Ok(value)
                        if matches!(
                            method,
                            methods::PLUGINS | methods::SELECT_PLUGIN_WORKSPACE
                        ) =>
                    {
                        let next = match card.plugins.apply(&value) {
                            Ok(next) => next,
                            Err(error) => {
                                tracing::warn!(method, "plugin response rejected: {error}");
                                card.error = Some(error.clone().into());
                                card.plugins.failed_with(error)
                            }
                        };
                        card.open_new_attempt(cx);
                        if let Some(next) = next {
                            card.request(methods::PLUGINS, next, cx);
                        }
                    }
                    Ok(value) if method == methods::CLOUD_ACCOUNT_SIGN_IN => {
                        if let Some(url) = zuse_viewport::onboarding::sign_in_url(&value) {
                            cx.open_url(url);
                        }
                    }
                    Ok(_) => {}
                    Err(error) => {
                        if card.import_inflight {
                            card.import_failed += 1;
                        }
                        card.error = Some(error.clone());
                        if plugin && let Some(next) = card.plugins.failed_with(error) {
                            card.request(methods::PLUGINS, next, cx);
                        }
                    }
                }
                if card.detail_menu.share_sent {
                    // A share's failure belongs in its dialog, where the
                    // member can rename and retry; success closes it.
                    let mut notice = card.plugins.notice.take().or_else(|| card.error.take());
                    zuse_viewport::plugin_share::settle(&mut card.detail_menu, &mut notice, cx);
                    if notice.is_some() {
                        card.plugins.notice = notice;
                    }
                }
                card.import_inflight = false;
                card.schedule_poll(cx);
                if !card.busy {
                    if let Some(next) = card.import_queue.pop_front() {
                        card.import_inflight = true;
                        card.request(methods::PLUGINS, next, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn schedule_poll(&mut self, cx: &mut Context<Self>) {
        self.poll = None;
        if !self.plugins.active_attempt() || self.busy {
            return;
        }
        let epoch = self.epoch;
        let id = self.plugins.attempt["id"].clone();
        // A sign-in may run in Personal while a workspace snapshot is shown.
        let tenant = json!(self.plugins.attempt_tenant());
        let snapshot = self.plugins.snapshot["tenantId"].clone();
        self.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch == epoch
                    && this.signed_in()
                    && !this.busy
                    && this.plugins.active_attempt()
                    && this.plugins.attempt["id"] == id
                    && this.plugins.snapshot["tenantId"] == snapshot
                {
                    this.request(
                        methods::PLUGINS,
                        json!({"action":"poll","tenantId":tenant,"attemptId":id}),
                        cx,
                    );
                }
            });
        }));
    }
}

/// One connection from the snapshot, joined with its catalog entry.
struct Connection {
    id: Value,
    label: String,
    description: String,
    domain: String,
    state: String,
    enabled: bool,
    /// The snapshot row, for owner badges and sharing actions.
    row: Value,
}

/// What first-run onboarding shows of the local MCP import. Never carries
/// env values or headers: only names, sources, summaries and counts.
pub struct ImportSummary {
    pub servers: Vec<(String, String, String, usize)>,
    pub selected: std::collections::BTreeSet<usize>,
    pub loading: bool,
    pub error: Option<String>,
    pub submitted: Option<(usize, usize)>,
    pub pending: usize,
    pub failed: usize,
}
impl ImportSummary {
    /// Servers that reached Plugins: queued minus failed, once done.
    pub fn added(&self) -> usize {
        self.submitted
            .map_or(0, |(queued, _)| queued.saturating_sub(self.failed))
    }
}

/// First-run onboarding drives sign-in and the local MCP import through the
/// same entity Settings uses, so both stay in step.
impl PluginsCard {
    pub fn account_ready(&self) -> bool {
        self.account_loaded
    }
    pub fn is_signed_in(&self) -> bool {
        self.signed_in()
    }
    pub fn signing_in(&self) -> bool {
        self.account.login.is_some() || (self.busy && !self.signed_in())
    }
    pub fn account_error(&self) -> Option<String> {
        self.error.clone().or_else(|| self.account.error.clone())
    }
    pub fn begin_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in(cx);
    }
    /// The plugin workspace is known once the first list after sign-in lands.
    pub fn workspace_ready(&self) -> bool {
        self.plugins.snapshot["tenantId"].is_string()
    }
    pub fn begin_import(&mut self, cx: &mut Context<Self>) {
        if self.import.is_none() {
            self.open_import(cx);
        }
    }
    pub fn import_summary(&self) -> Option<ImportSummary> {
        let import = self.import.as_ref()?;
        Some(ImportSummary {
            servers: import
                .servers
                .iter()
                .map(|s| (s.name.clone(), s.source.clone(), s.summary(), s.env.len()))
                .collect(),
            selected: import.selected.clone(),
            loading: import.loading,
            error: import.error.clone(),
            submitted: import.submitted,
            pending: self.import_queue.len() + usize::from(self.busy),
            failed: self.import_failed,
        })
    }
    pub fn toggle_imported_server(&mut self, index: usize, cx: &mut Context<Self>) {
        self.toggle_import(index, cx);
    }
    pub fn import_selected(&mut self, cx: &mut Context<Self>) {
        self.run_import(cx);
    }
}

/// Plugin cards in chat (`Connect`, `ConnectedPlugins`) read and drive the
/// same entity as Settings, so a connection made from a card shows up
/// everywhere at once.
impl PluginsCard {
    /// A newly published card may refer to a draft created after our last snapshot.
    pub fn refresh_for_chat(&mut self, cx: &mut Context<Self>) {
        if self.setup.is_none() && !self.plugins.active_attempt() {
            self.refresh(cx);
        }
    }

    /// What chat plugin cards show.
    pub fn directory(&self) -> zuse_viewport::ui_block::PluginDirectory {
        let connecting = self
            .plugins
            .active_attempt()
            .then(|| self.plugins.attempt["pluginId"].as_str().map(str::to_owned))
            .flatten();
        zuse_viewport::ui_block::PluginDirectory {
            snapshot: self.plugins.snapshot.clone(),
            signed_in: self.signed_in(),
            ready: self.account_loaded,
            connecting,
            busy: self.busy,
            unavailable: !zuse_viewport::cloud_gate::enabled() || !self.plugins.can_add(),
        }
    }

    /// A card's Connect or Add account. OAuth plugins start signing in right
    /// here (the provider's page opens in the browser) and the card follows
    /// along. Signed out, it starts the Zuse sign-in first. Returns `true`
    /// when the plugin needs its own page instead: it takes an API key in a
    /// form, the catalog doesn't list it, or signing in can't start right
    /// now (another sign-in is pending, or a request is in flight).
    pub fn connect_from_chat(&mut self, plugin_id: &str, cx: &mut Context<Self>) -> bool {
        if !self.signed_in() {
            self.sign_in(cx);
            return false;
        }
        let Some(definition) =
            zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false)
                .into_iter()
                .find(|plugin| plugin.id == plugin_id)
        else {
            return true;
        };
        if definition.api_key_header.is_some()
            || !self.plugins.can_add()
            || self.busy
            || self.plugins.active_attempt()
        {
            self.show_plugin(plugin_id, cx);
            return true;
        }
        self.start_oauth(&definition, cx);
        // Refused before it started (say the account connection is down):
        // the plugins page shows why.
        if !self.busy {
            self.show_plugin(plugin_id, cx);
            return true;
        }
        false
    }

    /// Select `plugin_id` on the plugins page (its detail view).
    pub fn show_plugin(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        self.connected_only = false;
        self.browse_selected = Some(plugin_id.to_owned());
        self.detail_menu = Default::default();
        cx.notify();
    }

    /// Show the catalog, searching for `query`.
    pub fn browse_for(&mut self, query: &str, cx: &mut Context<Self>) {
        self.connected_only = false;
        self.browse_selected = None;
        self.browse_page = 0;
        self.search
            .update(cx, |search, cx| search.set_text(query, cx));
        cx.notify();
    }

    /// Sign in to the Zuse account from a chat card.
    pub fn sign_in_from_chat(&mut self, cx: &mut Context<Self>) {
        self.sign_in(cx);
    }
}

impl PluginsCard {
    fn signed_in(&self) -> bool {
        self.account.user.is_some()
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        if self.signed_in() || self.busy || self.account.login.is_some() {
            return;
        }
        self.request(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}), cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.signed_in() {
            self.request(methods::PLUGINS, json!({"action":"list"}), cx);
        }
    }

    /// Connect a catalog plugin: signed out, sign in first; plugins keyed by
    /// an API key collect it in the setup form; the rest start hosted OAuth.
    fn connect(
        &mut self,
        definition: zuse_protocol::plugins::PluginDefinition,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_viewport::plugin_catalog as catalog;
        if self.busy || !self.plugins.can_add() {
            return;
        }
        let label = catalog::next_label(&self.plugins.snapshot, &definition);
        if !self.signed_in() {
            self.sign_in(cx);
            return;
        }
        if definition.api_key_header.is_some() {
            self.detail_menu
                .connect_focus
                .get_or_insert_with(|| cx.focus_handle());
            self.browse_selected = Some(definition.id.clone());
            self.open_setup(SetupTarget::Catalog(definition), window, cx);
            if let Some(form) = &self.setup {
                form.update(cx, |form, cx| {
                    form.set_connection_label(label, window, cx);
                    form.set_return_focus(self.detail_menu.connect_focus.clone());
                });
            }
        } else {
            self.start_oauth(&definition, cx);
        }
    }

    /// Start hosted OAuth for a catalog plugin under the next free label;
    /// the provider's page opens once the attempt comes back.
    fn start_oauth(
        &mut self,
        definition: &zuse_protocol::plugins::PluginDefinition,
        cx: &mut Context<Self>,
    ) {
        if self.busy || !self.plugins.can_add() {
            return;
        }
        let label = zuse_viewport::plugin_catalog::next_label(&self.plugins.snapshot, definition);
        let tenant = json!(self.plugins.connect_tenant());
        self.request(
            methods::PLUGINS,
            json!({
                "action": "connect",
                "tenantId": tenant,
                "pluginId": definition.id,
                "label": label,
                "requestId": uuid::Uuid::new_v4().to_string(),
                "returnTo": {"kind": "desktop", "port": 0},
            }),
            cx,
        );
    }

    fn add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_menu_open = false;
        if self.signed_in() {
            self.open_setup(SetupTarget::Server, window, cx);
        } else {
            self.sign_in(cx);
        }
    }

    fn open_import(&mut self, cx: &mut Context<Self>) {
        self.add_menu_open = false;
        if !self.signed_in() {
            self.sign_in(cx);
            return;
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        self.import = Some(LocalImport {
            servers: vec![],
            selected: Default::default(),
            loading: true,
            error: None,
            submitted: None,
        });
        let personal = self.plugins.snapshot["tenantId"]
            .as_str()
            .is_some_and(|t| t.starts_with("personal:"));
        self.import_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::DISCOVER_LOCAL_MCP_SERVERS, json!({}))
                .await;
            let _ = this.update(cx, |card, cx| {
                let Some(import) = card.import.as_mut() else {
                    return;
                };
                import.loading = false;
                match result.map(|v| {
                    serde_json::from_value::<Vec<zuse_protocol::plugin_setup::DetectedServer>>(
                        v["servers"].clone(),
                    )
                }) {
                    Ok(Ok(servers)) => {
                        // Organizations only take remote servers, like the manual form.
                        import.selected = servers
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| personal || s.url.is_some())
                            .map(|(i, _)| i)
                            .collect();
                        import.servers = servers;
                    }
                    Ok(Err(_)) => {
                        import.error = Some("This computer's MCP settings couldn't be read.".into())
                    }
                    Err(error) => import.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn toggle_import(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(import) = self.import.as_mut().filter(|i| i.submitted.is_none()) {
            if !import.selected.remove(&index) {
                import.selected.insert(index);
            }
            cx.notify();
        }
    }
    fn run_import(&mut self, cx: &mut Context<Self>) {
        let Some(tenant) = self.plugins.snapshot["tenantId"]
            .as_str()
            .map(str::to_owned)
        else {
            return;
        };
        let Some(import) = self.import.as_mut().filter(|i| i.submitted.is_none()) else {
            return;
        };
        let mut queued = 0;
        let mut skipped = 0;
        for index in import.selected.clone() {
            let request = import.servers[index]
                .request(
                    &tenant,
                    zuse_protocol::plugins::PluginReturnTo::Desktop { port: 0 },
                )
                .ok()
                .and_then(|r| serde_json::to_value(r).ok());
            match request {
                Some(value) => {
                    self.import_queue.push_back(value);
                    queued += 1;
                }
                None => skipped += 1,
            }
        }
        import.submitted = Some((queued, skipped));
        self.import_failed = 0;
        if !self.busy {
            if let Some(next) = self.import_queue.pop_front() {
                self.import_inflight = true;
                self.request(methods::PLUGINS, next, cx);
            }
        }
        cx.notify();
    }

    fn render_import(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let import = self.import.as_ref()?;
        let mut card = widgets::section_card(theme).mt_0();
        if import.loading {
            card = card.child(widgets::card_row(theme, true).child(widgets::row_copy(
                theme,
                "Looking for MCP servers…",
                "Checking the agent apps on this computer.",
            )));
        } else if let Some(error) = &import.error {
            card = card.child(widgets::card_row(theme, true).child(widgets::row_copy(
                theme,
                "Couldn't read local settings",
                error,
            )));
        } else if import.servers.is_empty() {
            card = card.child(widgets::card_row(theme, true).child(widgets::row_copy(
                theme,
                "No MCP servers found",
                "None of the agent apps on this computer has an MCP server configured yet.",
            )));
        } else {
            for (index, server) in import.servers.iter().enumerate() {
                let on = import.selected.contains(&index);
                let mut meta = vec![
                    div().child(server.source.clone()).into_any_element(),
                    div()
                        .truncate()
                        .child(SensitiveText::new(server.summary()))
                        .into_any_element(),
                ];
                if !server.env.is_empty() {
                    meta.push(
                        div()
                            .child(format!(
                                "{} environment value{}",
                                server.env.len(),
                                if server.env.len() == 1 { "" } else { "s" }
                            ))
                            .into_any_element(),
                    );
                }
                card = card.child(
                    widgets::card_row(theme, index == 0)
                        .id(("plugins-import-server", index))
                        .flex_nowrap()
                        .cursor_pointer()
                        .role(gpui::Role::CheckBox)
                        .aria_label(SharedString::from(server.name.clone()))
                        .aria_toggled(if on {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .tab_index(0)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_import(index, cx)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(widgets::row_title(theme, server.name.clone()))
                                .child(widgets::meta_line(theme, meta)),
                        )
                        .child(widgets::toggle_switch(
                            theme,
                            on,
                            format!("plugins-import-{index}"),
                        )),
                );
            }
        }
        let count = import.selected.len();
        let footer = match import.submitted {
            Some((queued, skipped)) => {
                let pending = self.import_queue.len() + usize::from(self.busy);
                widgets::card_row(theme, false).child(widgets::row_copy(
                    theme,
                    &if pending > 0 {
                        format!("Adding {queued} server{}…", if queued == 1 { "" } else { "s" })
                    } else {
                        format!("Added {queued} server{}", if queued == 1 { "" } else { "s" })
                    },
                    &if skipped > 0 {
                        format!("{skipped} couldn't be imported here: organizations accept HTTPS servers only, and local commands need a valid configuration.")
                    } else {
                        "They appear under Connected below.".to_owned()
                    },
                ))
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Outlined, "Done")
                        .id("plugins-import-done")
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.import = None;
                            cx.notify();
                        })),
                )
            }
            None => widgets::card_row(theme, false)
                .child(div().flex_1())
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Quiet, "Cancel")
                        .id("plugins-import-cancel")
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.import = None;
                            this.import_task = None;
                            cx.notify();
                        })),
                )
                .when(!import.loading && count > 0, |row| {
                    row.child(
                        widgets::text_action(
                            theme,
                            widgets::ActionTone::Solid,
                            format!("Import {count}"),
                        )
                        .id("plugins-import-run")
                        .role(gpui::Role::Button)
                        .tab_index(0)
                        .on_click(cx.listener(|this, _, _, cx| this.run_import(cx))),
                    )
                }),
        };
        Some(
            widgets::group(
                theme,
                "Import from this computer",
                "MCP servers already set up in the agent apps on this computer. Choose which ones agents should get in every chat.",
            )
            .child(card.child(footer))
            .into_any_element(),
        )
    }

    fn set_enabled(&mut self, connection: Value, enabled: bool, cx: &mut Context<Self>) {
        let tenant = json!(
            self.plugins
                .row_tenant(connection.as_str().unwrap_or_default())
        );
        self.request(
            methods::PLUGINS,
            json!({"action":"setEnabled","tenantId":tenant,"connectionId":connection,"enabled":enabled}),
            cx,
        );
    }

    pub(crate) fn has_installed_plugin(&self) -> bool {
        self.plugins.snapshot["connections"]
            .as_array()
            .is_some_and(|connections| !connections.is_empty())
    }

    fn connections(&self) -> Vec<Connection> {
        let catalog = zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false);
        self.plugins.snapshot["connections"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                let plugin_id = row["pluginId"].as_str().unwrap_or_default();
                let definition = catalog.iter().find(|item| item.id == plugin_id);
                Connection {
                    id: row["id"].clone(),
                    label: row["label"]
                        .as_str()
                        .filter(|label| !label.is_empty())
                        .map(str::to_owned)
                        .or_else(|| definition.map(|item| item.name.clone()))
                        .unwrap_or_else(|| "Plugin".into()),
                    description: definition
                        .map(|item| item.description.clone())
                        .unwrap_or_default(),
                    domain: definition
                        .map(|item| item.domain.clone())
                        .unwrap_or_default(),
                    state: row["state"].as_str().unwrap_or_default().to_owned(),
                    enabled: row["enabled"] != false,
                    row: row.clone(),
                }
            })
            .collect()
    }

    fn connected_count(&self) -> usize {
        zuse_viewport::plugin_catalog::connected_count(&self.plugins.snapshot)
    }

    /// Progress, notices and prompts both views show above their lists: the
    /// account's device login, errors, the setup form, a removal to confirm
    /// and a hosted sign-in in flight.
    fn render_status(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.render_status_except(theme, None, cx)
    }
    /// Plugins connected on the previous plugin service that are not
    /// connected here yet, until each is reconnected or the list dismissed.
    fn moved_plugins(&self, cx: &App) -> Vec<zuse_protocol::plugins::MovedPlugin> {
        if !self.signed_in() {
            return Vec::new();
        }
        moved_plugins(
            &self.plugins.snapshot,
            crate::settings::current(cx).plugins_moved_dismissed,
        )
    }

    /// "Reconnect your plugins": plugins now connect through the cloud API,
    /// so each one connected before is signed in to once more.
    fn render_moved(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let moved = self.moved_plugins(cx);
        if moved.is_empty() {
            return None;
        }
        let rows = moved.into_iter().enumerate().map(|(index, plugin)| {
            let action = if plugin.custom {
                "Add again"
            } else {
                "Reconnect"
            };
            widgets::card_row(theme, false)
                .child(
                    div()
                        .flex_1()
                        .text_size(crate::typography::text_xs())
                        .child(plugin.name.clone()),
                )
                .child(
                    widgets::text_action(theme, widgets::ActionTone::Solid, action)
                        .id(("reconnect-moved-plugin", index))
                        .tab_index(0)
                        .role(gpui::Role::Button)
                        .when(self.busy || self.plugins.active_attempt(), |v| {
                            v.opacity(0.5)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.reconnect_moved(&plugin, window, cx)
                        })),
                )
                .into_any_element()
        });
        Some(
            widgets::section_card(theme)
                .mt_0()
                .child(
                    widgets::card_row(theme, true)
                        .child(catalog_ui::title_block(
                            theme,
                            "Reconnect your plugins",
                            "Plugins now connect through Zuse Cloud, so local and cloud chats share them. Reconnect these once.",
                            crate::typography::TEXT_SM,
                            crate::typography::TEXT_XS,
                        ))
                        .child(
                            widgets::text_action(theme, widgets::ActionTone::Quiet, "Dismiss")
                                .id("dismiss-moved-plugins")
                                .tab_index(0)
                                .role(gpui::Role::Button)
                                .on_click(cx.listener(|_, _, _, cx| {
                                    crate::settings::update(
                                        crate::settings::SavePolicy::Immediate,
                                        cx,
                                        |settings| settings.plugins_moved_dismissed = true,
                                    );
                                    cx.notify();
                                })),
                        ),
                )
                .children(rows)
                .into_any_element(),
        )
    }

    /// Sign in to a moved plugin right away when it uses OAuth; a key-based
    /// plugin opens its page, and a server added by URL opens the Add form.
    fn reconnect_moved(
        &mut self,
        plugin: &zuse_protocol::plugins::MovedPlugin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.plugins.active_attempt() {
            return;
        }
        if plugin.custom {
            self.add_server(window, cx);
            return;
        }
        match zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false)
            .into_iter()
            .find(|definition| definition.id == plugin.plugin_id)
        {
            Some(definition)
                if definition.api_key_header.is_none()
                    && self.plugins.snapshot["canManage"] != false =>
            {
                self.start_oauth(&definition, cx)
            }
            Some(_) => {
                self.show_plugin(&plugin.plugin_id, cx);
                window.dispatch_action(Box::new(OpenPluginsPage), cx);
            }
            None => {
                self.browse_for(&plugin.name, cx);
                window.dispatch_action(Box::new(OpenPluginsPage), cx);
            }
        }
    }

    /// [`Self::render_status`] without an error the page already shows inline.
    fn render_status_except(
        &self,
        theme: &Theme,
        shown: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut items: Vec<AnyElement> = Vec::new();
        let button = |id: &'static str, label: &str| {
            widgets::text_action(theme, widgets::ActionTone::Outlined, label.to_owned())
                .id(id)
                .tab_index(0)
                .role(gpui::Role::Button)
        };
        if let Some(login) = self.account.login.clone() {
            items.push(
                widgets::section_card(theme)
                    .mt_0()
                    .child(
                        widgets::card_row(theme, true)
                            .child(catalog_ui::title_block(
                                theme,
                                "Finish signing in",
                                tr(cx, msg::providers::accounts_waiting),
                                crate::typography::TEXT_SM,
                                crate::typography::TEXT_XS,
                            ))
                            .child(button("open-cloud-login", "Continue in browser").on_click(
                                move |_, _, cx| {
                                    if login.url.starts_with("https://") {
                                        cx.open_url(&login.url);
                                    }
                                },
                            )),
                    )
                    .into_any_element(),
            );
        }
        if let Some(error) = self
            .account_watch_error
            .clone()
            .or_else(|| self.error.clone())
            .or_else(|| self.account.error.clone())
            .filter(|error| Some(error.as_str()) != shown)
        {
            items.push(widgets::error_strip(theme, error).mt_0().into_any_element());
        }
        items.extend(self.render_moved(theme, cx));
        if let Some(notice) = self.plugins.notice.clone() {
            items.push(
                div()
                    .id("plugin-notice")
                    .role(gpui::Role::Status)
                    .px(px(8.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(SensitiveText::new(notice))
                    .into_any_element(),
            );
        }
        if self.signed_in() && !self.plugins.can_add() {
            items.push(
                div()
                    .px(px(8.))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(tr(
                        cx,
                        msg::native::only_workspace_administrators_can_manage_these_connections,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(form) = self.setup.clone().filter(|form| !form.read(cx).is_inline()) {
            items.push(div().absolute().child(form).into_any_element());
        }
        if self.plugins.confirmation.is_some() {
            if let Some(dialog) = &self.detail_menu.removal {
                dialog.update(cx, |dialog, cx| {
                    dialog.sync(
                        self.busy,
                        self.error.clone().or(self.plugins.notice.clone()),
                        cx,
                    )
                });
                items.push(div().absolute().child(dialog.clone()).into_any_element());
            }
        }
        if let Some(dialog) = &self.detail_menu.share {
            let busy = self.busy;
            dialog.update(cx, |dialog, cx| dialog.sync(busy, cx));
            items.push(div().absolute().child(dialog.clone()).into_any_element());
        }
        if self.plugins.active_attempt() {
            let id = self.plugins.attempt["pluginId"]
                .as_str()
                .unwrap_or_default();
            let name = zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false)
                .into_iter()
                .find(|p| p.id == id)
                .map(|p| p.name)
                .unwrap_or_else(|| "plugin".into());
            items.push(zuse_viewport::plugin_detail::pending(&name,self.plugins.attempt["authorizationUrl"].as_str(),self.busy,
                SetupColors{text:theme.text,muted:theme.text_muted,background:theme.surface_card,border:theme.border,danger:theme.danger},cx,
                |this,_,cx|this.request(methods::PLUGINS,json!({"action":"cancel","tenantId":this.plugins.attempt_tenant(),"attemptId":this.plugins.attempt["id"]}),cx)));
        }

        items
    }

    /// The signed-out explanation shared by both views.
    fn render_sign_in_card(&self, _theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        zuse_viewport::plugin_catalog::signed_out(
            self.busy || !self.account_loaded || self.account.login.is_some(),
            |this, _, cx| this.sign_in(cx),
            cx,
        )
    }

    /// The title opens plugin details; the trailing action connects an account.
    fn render_browse_row(
        &self,
        theme: &Theme,
        definition: zuse_protocol::plugins::PluginDefinition,
        section: &'static str,
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_native = zuse_viewport::plugin_catalog::is_native_connector(&definition.id);
        let connected = if is_native {
            self.native_connected(&definition.id, cx)
        } else {
            zuse_viewport::plugin_catalog::connected(&self.plugins.snapshot, &definition.id)
        };
        let selected = definition.id.clone();
        div()
            .id((section, index))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.))
            .p(px(8.))
            .rounded(px(10.))
            .hover(|view| view.bg(theme.settings_frame_bg().opacity(0.45)))
            .child(
                div()
                    .id((SharedString::from(format!("{section}-details")), index))
                    .role(gpui::Role::Button)
                    .tab_index(0)
                    .aria_label(format!("Open {} details", definition.name))
                    .cursor_pointer()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(catalog_ui::plugin_logo(
                        theme,
                        &definition.domain,
                        &definition.name,
                        36.,
                    ))
                    .child(zuse_viewport::plugin_catalog::title(
                        &definition,
                        theme.text,
                        theme.text_muted,
                        theme.settings_frame_bg(),
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.browse_selected = Some(selected.clone());
                        this.detail_menu = Default::default();
                        cx.notify();
                    })),
            )
            .child(
                catalog_ui::icon_button(
                    theme,
                    (SharedString::from(format!("{section}-connect")), index),
                    if connected {
                        crate::icons::CHECK
                    } else {
                        crate::icons::PLUS
                    },
                    if connected {
                        "Connected"
                    } else {
                        "Connect plugin"
                    },
                )
                .rounded_full()
                .bg(theme.settings_frame_bg())
                .when(
                    !connected
                        && (self.busy
                            || self.plugins.active_attempt()
                            || !self.plugins.can_add()
                            || self.locked(cx)),
                    |v| v.opacity(0.5).cursor_default(),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if connected || is_native || this.locked(cx) {
                        this.browse_selected = Some(definition.id.clone());
                        this.detail_menu = Default::default();
                        cx.notify();
                    } else {
                        this.connect(definition.clone(), window, cx);
                    }
                })),
            )
            .into_any_element()
    }

    /// Sharing actions on a plugin row: share (dialog), make personal,
    /// connect your own account or reconnect, and removal.
    fn row_action(
        &mut self,
        action: zuse_viewport::plugin_share::RowAction,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_viewport::plugin_share::{self as share, RowAction, ShareEvent};
        let Some(row) = self.plugins.row(id).cloned() else {
            return;
        };
        if self.busy {
            return;
        }
        let snapshot = self.plugins.snapshot.clone();
        match action {
            RowAction::Share => {
                let theme = Theme::of(cx).for_settings_surface();
                let colors = SetupColors {
                    text: theme.text,
                    muted: theme.text_muted,
                    background: zuse_viewport::palette::rgb(0x191c1a).into(),
                    border: theme.border,
                    danger: theme.danger,
                };
                share::open(
                    &mut self.detail_menu,
                    &row,
                    &snapshot,
                    colors,
                    window,
                    cx,
                    |this: &mut Self, event, cx| {
                        match event {
                            ShareEvent::Cancel => share::close(&mut this.detail_menu),
                            ShareEvent::Submit(request) => {
                                if !this.busy {
                                    this.detail_menu.share_sent = true;
                                    this.request(methods::PLUGINS, request.clone(), cx);
                                    if !this.busy {
                                        // Not sent: show why in the dialog.
                                        let mut notice = this.error.take();
                                        share::settle(&mut this.detail_menu, &mut notice, cx);
                                    }
                                }
                            }
                        }
                        cx.notify();
                    },
                );
            }
            RowAction::Connect => {
                let definition = zuse_viewport::plugin_catalog::catalog(&snapshot, "", false)
                    .into_iter()
                    .find(|p| row["pluginId"] == p.id);
                match definition {
                    Some(definition) if definition.api_key_header.is_some() => {
                        self.browse_selected = Some(definition.id.clone());
                        self.open_setup_in(
                            SetupTarget::Catalog(definition),
                            Some(id.to_owned()),
                            window,
                            cx,
                        );
                    }
                    _ => self.request(
                        methods::PLUGINS,
                        share::action_request(
                            action,
                            &row,
                            &snapshot,
                            json!({"kind":"desktop","port":0}),
                        ),
                        cx,
                    ),
                }
            }
            _ => self.request(
                methods::PLUGINS,
                share::action_request(action, &row, &snapshot, Value::Null),
                cx,
            ),
        }
        cx.notify();
    }

    fn detail_action(
        &mut self,
        action: zuse_viewport::plugin_detail::Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use zuse_viewport::plugin_detail::Action;
        let selected = self.browse_selected.as_ref().and_then(|id| {
            zuse_viewport::plugin_catalog::catalog(&self.plugins.snapshot, "", false)
                .into_iter()
                .find(|p| &p.id == id)
        });
        match action {
            Action::Back => {
                self.setup = None;
                self.setup_events = None;
                self.browse_selected = None;
                self.detail_menu = Default::default();
            }
            Action::MenuToggle => self.detail_menu.toggle(),
            Action::MenuClose => self.detail_menu.close(),
            Action::AccountMenu(id) => self.detail_menu.toggle_account(id, window, cx),
            Action::AccountClose => self.detail_menu.close_account(true, window, cx),
            Action::AccountDismiss => self.detail_menu.close_account(false, window, cx),
            Action::Connect => {
                if let Some(definition) = selected {
                    self.connect(definition, window, cx);
                }
            }
            Action::Toggle { id, enabled } => self.set_enabled(json!(id), enabled, cx),
            Action::Reconnect(id) => self.reconnect_connection(&id, window, cx),
            Action::Disconnect(id) => {
                let tenant = json!(self.plugins.row_tenant(&id));
                self.request(
                    methods::PLUGINS,
                    json!({"action":"disconnect","tenantId":tenant,"connectionId":id}),
                    cx,
                )
            }
            Action::Row(row_action, id) => self.row_action(row_action, &id, window, cx),
            Action::RemoveServer => {
                if let Some(definition) = selected {
                    self.ask_removal(
                        zuse_protocol::plugin_state::Removal::Server,
                        &definition.id,
                        cx,
                    );
                    if self.plugins.confirmation.is_some() {
                        let theme = Theme::of(cx).for_settings_surface();
                        let colors = SetupColors {
                            text: theme.text,
                            muted: theme.text_muted,
                            background: zuse_viewport::palette::rgb(0x191c1a).into(),
                            border: theme.border,
                            danger: theme.danger,
                        };
                        let dialog = cx.new(|cx| {
                            zuse_viewport::plugin_removal::ServerRemoval::new(
                                definition.name,
                                colors,
                                window,
                                cx,
                            )
                        });
                        self.detail_menu.removal_events =
                            Some(cx.subscribe(&dialog, |this, _, event, cx| {
                                match event {
                                    zuse_viewport::plugin_removal::Event::Cancel => {
                                        this.plugins.confirmation = None
                                    }
                                    zuse_viewport::plugin_removal::Event::Remove => {
                                        this.confirm_removal(cx)
                                    }
                                }
                                cx.notify();
                            }));
                        self.detail_menu.removal = Some(dialog);
                    }
                }
            }
        }
        cx.notify();
    }

    fn render_browse_section(
        &self,
        theme: &Theme,
        title: &'static str,
        section: &'static str,
        items: Vec<zuse_protocol::plugins::PluginDefinition>,
        two_columns: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = items
            .into_iter()
            .enumerate()
            .map(|(index, item)| self.render_browse_row(theme, item, section, index, cx))
            .collect::<Vec<_>>()
            .into_iter();
        let mut grid = div().flex().flex_col().gap(px(2.));
        while let Some(left) = rows.next() {
            if !two_columns {
                grid = grid.child(left);
                continue;
            }
            grid = grid.child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(div().flex_1().min_w_0().child(left))
                    .child(div().flex_1().min_w_0().children(rows.next())),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(catalog_ui::section_label(theme, title))
            .child(grid)
            .into_any_element()
    }

    /// The administrator allows no plugins and MCP servers here. They stay
    /// listed, so they can still be turned off and removed.
    fn locked(&self, cx: &App) -> bool {
        self.state.read(cx).managed_off(Capability::PluginsAndMcp)
    }

    /// The main-area browse page: title, toolbar, Browse / Connected tabs,
    /// then Featured and All plugins as a two-column grid.
    pub fn render_browse(
        &mut self,
        scroll: &gpui::ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.state.read(cx).workspace_content_revoked {
            return div()
                .p(px(16.))
                .child("You no longer have access to this workspace.")
                .into_any_element();
        }
        use zuse_viewport::plugin_catalog as catalog;
        let theme = Theme::of(cx).clone();
        let padding = catalog_ui::page_padding(
            f32::from(window.viewport_size().width) - crate::shell::page_sidebar_inset(cx),
        );
        zuse_viewport::palette::set_light(theme.appearance.is_light());
        if let Some(definition) = self.browse_selected.as_ref().and_then(|id| {
            catalog::catalog(&self.plugins.snapshot, "", false)
                .into_iter()
                .find(|p| &p.id == id)
        }) {
            if catalog::is_native_connector(&definition.id) {
                let back = div()
                    .id("plugins-native-back")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_sm()
                    .text_color(theme.text_muted)
                    .hover(|s| s.text_color(theme.text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.browse_selected = None;
                        cx.notify();
                    }))
                    .child("← Plugins")
                    .child(div().text_color(theme.text_faint).child("/"))
                    .child(div().text_color(theme.text).child(definition.name.clone()));
                let native_body: AnyElement = match definition.id.as_str() {
                    "slack" => match &self.native_panels {
                        Some((_, slack)) => slack.clone().into_any_element(),
                        None => div()
                            .text_sm()
                            .text_color(theme.text_muted)
                            .child("Sign in to connect Slack workspaces.")
                            .into_any_element(),
                    },
                    "github" => match &self.native_panels {
                        Some((repos, _)) => repos.clone().into_any_element(),
                        None => div()
                            .text_sm()
                            .text_color(theme.text_muted)
                            .child("Sign in to connect GitHub organizations and repositories.")
                            .into_any_element(),
                    },
                    "discord" => self.render_discord_connector(&theme, cx),
                    _ => div().into_any_element(),
                };
                return div()
                    .id("plugins-page")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .child(
                        div()
                            .w_full()
                            .max_w(px(catalog_ui::PAGE_MAX_WIDTH))
                            .mx_auto()
                            .px(px(padding))
                            .py(px(32.))
                            .flex()
                            .flex_col()
                            .gap(px(20.))
                            .child(back)
                            .child(native_body),
                    )
                    .into_any_element();
            }
            let colors = SetupColors {
                text: theme.text,
                muted: theme.text_muted,
                background: theme.surface_card,
                border: theme.border,
                danger: theme.danger,
            };
            let status = self.render_status(&theme, cx);
            return div()
                .id("plugins-page")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(
                    div()
                        .w_full()
                        .max_w(px(catalog_ui::PAGE_MAX_WIDTH))
                        .mx_auto()
                        .px(px(padding))
                        .py(px(32.))
                        .flex()
                        .flex_col()
                        .gap(px(20.))
                        .children(status)
                        .child(zuse_viewport::plugin_detail::render(
                            &definition,
                            &self.plugins.snapshot,
                            self.busy || self.plugins.active_attempt(),
                            &mut self.detail_menu,
                            self.setup.clone().filter(|form| form.read(cx).is_inline()),
                            colors,
                            cx,
                            Self::detail_action,
                        )),
                )
                .into_any_element();
        }
        let query = self.search.read(cx).text().trim().to_lowercase();
        if query != self.browse_query {
            self.browse_query = query.clone();
            self.browse_page = 0;
        }
        let listing = catalog::browse(
            &self.plugins.snapshot,
            &query,
            self.connected_only,
            self.browse_page,
        );
        let connected = self.connected_count();
        let mut sections: Vec<AnyElement> = Vec::new();
        if self.locked(cx) {
            sections.push(managed::lock(&theme, cx).px(px(8.)).into_any_element());
        }
        if !self.signed_in() {
            sections.push(self.render_sign_in_card(&theme, cx).into_any_element());
        } else if !self.plugins.snapshot["catalog"].is_array() {
            sections.push(
                div()
                    .py(px(32.))
                    .text_color(theme.text_muted)
                    .child(if self.busy {
                        crate::localization::text("plugins-plugins_loading", cx)
                    } else {
                        self.plugins.unavailable_message()
                    })
                    .into_any_element(),
            );
        } else if listing.sections.is_empty() {
            sections.push(
                div()
                    .px(px(8.))
                    .py(px(24.))
                    .text_size(px(12.))
                    .text_color(theme.text_muted)
                    .child(if self.connected_only && query.is_empty() {
                        "No plugins connected yet"
                    } else {
                        "No plugins match your search"
                    })
                    .into_any_element(),
            );
        } else {
            for section in listing.sections {
                sections.push(self.render_browse_section(
                    &theme,
                    section.title,
                    section.key,
                    section.items,
                    window.viewport_size().width >= px(1024.),
                    cx,
                ));
            }
            if listing.more {
                sections.push(
                    catalog_ui::secondary_button(&theme, "plugins-show-more")
                        .self_start()
                        .child(tr(cx, msg::plugins::plugins_show_more))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.browse_page += 1;
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
        }
        let card = cx.entity();
        let tabs = catalog_ui::workspace_tabs(
            &theme,
            "plugins-tab",
            "Filter plugins",
            &[
                ("Browse", None, None),
                ("Connected", None, (connected > 0).then_some(connected)),
            ],
            usize::from(self.connected_only),
            |index, tab| {
                let card = card.clone();
                catalog_ui::activate(tab, move |_, cx| {
                    card.update(cx, |this, cx| {
                        this.connected_only = index == 1;
                        this.browse_page = 0;
                        cx.notify();
                    });
                })
            },
        );
        let toolbar = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(catalog_ui::search_field(
                &theme,
                Some(224.),
                self.search.clone().into_any_element(),
            ))
            .when(self.signed_in(), |view| {
                view.child(
                    catalog_ui::secondary_button(&theme, "add-hosted-server")
                        .child(tr(cx, msg::plugins::plugins_add_server))
                        .when(!self.plugins.can_add() || self.busy, |v| v.opacity(0.5))
                        .on_click(cx.listener(|this, _, window, cx| this.add_server(window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                catalog_ui::icon_button(
                    &theme,
                    "refresh-hosted-plugins",
                    crate::icons::REFRESH,
                    "Refresh plugins",
                )
                .when(self.busy, |el| el.opacity(0.5))
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            );
        // The empty page names the read failure itself; don't repeat it above.
        let inline_error = (self.signed_in() && !self.plugins.snapshot["catalog"].is_array())
            .then(|| self.plugins.load_error.clone())
            .flatten();
        let status = self.render_status_except(&theme, inline_error.as_deref(), cx);
        let hover = theme.glass_hover();
        let strong = theme.text_strong;
        let back_button = catalog_ui::activate(
            div()
                .id("plugins-page-back")
                .self_start()
                .h(px(26.))
                .ml(px(-8.))
                .pl(px(6.))
                .pr(px(10.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .gap(px(5.))
                .text_size(px(12.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_muted)
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label("Back")
                .tab_index(0)
                .focus_visible(|style| style.border_1().border_color(theme.accent))
                .hover(move |style| style.bg(hover).text_color(strong))
                .child(
                    crate::icons::icon(crate::icons::ALT_ARROW_LEFT)
                        .size(px(14.))
                        .text_color(theme.text_muted),
                )
                .child("Back"),
            |window, cx| {
                window.dispatch_action(Box::new(ClosePluginsPage), cx);
            },
        );
        div()
            .id("plugins-page")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .text_color(theme.text)
            .child(
                div()
                    .w_full()
                    .max_w(px(catalog_ui::PAGE_MAX_WIDTH))
                    .mx_auto()
                    .px(px(padding))
                    .pt(px(24.))
                    .pb(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .text_size(crate::typography::text_xs())
                    .line_height(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(16.))
                            .child(back_button)
                            .child(catalog_ui::page_heading(
                                &theme,
                                tr(cx, msg::plugins::plugins_back),
                                tr(cx, msg::plugins::plugins_subtitle),
                            ))
                            .child(toolbar),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(tabs)
                            .children(catalog_ui::page_tabs(&theme, false)),
                    )
                    .children(status)
                    .children(sections),
            )
            .into_any_element()
    }

    /// Settings → Plugins when signed in: tabs, search and Add on one row,
    /// then the Connected frame.
    fn render_installed(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let locked = self.locked(cx);
        let query = self.installed_search.read(cx).text().trim().to_lowercase();
        let connections = self.connections();
        let total = connections.len();
        let shown: Vec<Connection> = connections
            .into_iter()
            .filter(|connection| {
                query.is_empty()
                    || format!("{} {}", connection.label, connection.description)
                        .to_lowercase()
                        .contains(&query)
            })
            .collect();
        let tabs = catalog_ui::segmented_tabs(
            theme,
            "plugins-settings-tab",
            &[("Plugins", Some(total))],
            0,
            |_, tab| tab,
        );
        let popup = theme.for_popup();
        let add_menu = self.add_menu_open.then(|| {
            let row = |id: &'static str, icon: &'static str, label: &'static str| {
                popover::menu_row(&popup, false, id)
                    .id(id)
                    .role(gpui::Role::MenuItem)
                    .child(
                        crate::icons::icon(icon)
                            .size(px(14.))
                            .text_color(popup.text_muted),
                    )
                    .child(label)
            };
            popover::anchored_menu_below_end(
                "plugins-add-menu",
                popover::popover_card(&popup)
                    .w(px(200.))
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.add_menu_open = false;
                        this.add_menu_closed = Some(std::time::Instant::now());
                        cx.notify();
                    }))
                    .child(
                        row(
                            "plugins-add-browse",
                            crate::icons::SETTINGS_PLUGINS,
                            "Browse plugins",
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.add_menu_open = false;
                            window.dispatch_action(Box::new(OpenPluginsPage), cx);
                        })),
                    )
                    .child(
                        row("plugins-add-server", crate::icons::PLUS, "Add MCP server").on_click(
                            cx.listener(|this, _, window, cx| this.add_server(window, cx)),
                        ),
                    )
                    .child(
                        row(
                            "plugins-import-local",
                            crate::icons::PLUS,
                            "Import from this computer",
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.open_import(cx))),
                    )
                    .into_any_element(),
                None,
            )
        });
        let header = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(tabs)
            .when(locked, |header| header.child(managed::lock(theme, cx)))
            .child(div().flex_1())
            .child(catalog_ui::search_field(
                theme,
                Some(192.),
                self.installed_search.clone().into_any_element(),
            ))
            .child(
                div()
                    .relative()
                    .child(
                        catalog_ui::secondary_button(theme, "plugins-add")
                            .aria_expanded(self.add_menu_open)
                            .child(tr(cx, msg::common::add))
                            .child(
                                crate::icons::icon(crate::icons::ALT_ARROW_DOWN)
                                    .size(px(12.))
                                    .text_color(theme.text_muted),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                let just_closed = this.add_menu_closed.is_some_and(|at| {
                                    at.elapsed() < std::time::Duration::from_millis(300)
                                });
                                this.add_menu_open = !this.add_menu_open && !just_closed;
                                this.add_menu_closed = None;
                                cx.notify();
                            })),
                    )
                    .children(add_menu),
            );
        let body: AnyElement = if shown.is_empty() {
            div()
                .py(px(28.))
                .px(px(16.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.))
                .child(widgets::row_title(
                    theme,
                    if total == 0 {
                        "No plugins connected yet"
                    } else {
                        "No connected plugins match your search"
                    },
                ))
                .when(total == 0, |el| {
                    el.child(
                        div()
                            .text_size(crate::typography::text_xs())
                            .text_color(theme.text_muted)
                            .child(tr(cx, msg::native::connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat)),
                    )
                    .child(
                        catalog_ui::secondary_button(theme, "plugins-browse")
                            .mt(px(10.))
                            .child(tr(cx, msg::plugins::plugins_settings_browse))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(OpenPluginsPage), cx)
                            }),
                    )
                })
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .children(shown.into_iter().enumerate().map(|(index, connection)| {
                    let id = connection.id.clone();
                    let remove_id = connection.id.as_str().unwrap_or_default().to_owned();
                    let enabled = connection.enabled;
                    let group = SharedString::from(format!("plugin-connection-{index}"));
                    use zuse_viewport::plugin_share::{self as share, RowAction};
                    let description = match share::row_detail(&connection.row) {
                        Some(note) => note.to_owned(),
                        None if share::needs_connection(&connection.row) => {
                            connection.description.clone()
                        }
                        None => match connection.state.as_str() {
                            "connected" | "" => connection.description.clone(),
                            "needs-auth" => "Reconnect to grant access".into(),
                            "connecting" => "Connecting…".into(),
                            "error" => "Connection failed. Reconnect from the catalog.".into(),
                            other => other.to_owned(),
                        },
                    };
                    // Owner pill (workspace views list personal and workspace
                    // plugins) and a warning pill when a sign-in is needed.
                    let owner = self
                        .plugins
                        .is_workspace()
                        .then(|| share::owner_pill(&connection.row));
                    let status = share::status_pill(&connection.row);
                    let manageable = self.plugins.can_manage_row(&remove_id);
                    let workspace_row = connection.row["owner"] == "organization";
                    let remove_tenant = json!(self.plugins.row_tenant(&remove_id));
                    let actions = share::row_actions(&connection.row, &self.plugins.snapshot);
                    let connect = actions.contains(&RowAction::Connect);
                    // The other actions live in the row's ⋯ menu.
                    let mut entries: Vec<(&'static str, &'static str, &'static str, bool, Option<RowAction>)> =
                        share::menu_actions(&connection.row, &self.plugins.snapshot)
                            .into_iter()
                            .map(|action| {
                                let glyph = match action {
                                    RowAction::Share | RowAction::MakePersonal => {
                                        crate::icons::TOOL_AGENT
                                    }
                                    _ => crate::icons::TRASH_BIN_MINIMALISTIC,
                                };
                                (action.key(), glyph, action.title(), action.danger(), Some(action))
                            })
                            .collect();
                    let can_reconnect = !zuse_protocol::plugins::is_local_server(&remove_id)
                        && !connect
                        && (manageable
                            || (workspace_row
                                && connection.row["signIn"] == "member"
                                && connection.row["memberConnectionId"].is_string()));
                    if can_reconnect {
                        entries.insert(
                            0,
                            (
                                "reconnect",
                                crate::icons::REFRESH,
                                "Reconnect",
                                false,
                                None,
                            ),
                        );
                    }
                    if manageable && !workspace_row {
                        entries.push((
                            "disconnect",
                            crate::icons::TRASH_BIN_MINIMALISTIC,
                            "Disconnect",
                            true,
                            None,
                        ));
                    }
                    let menu_open =
                        self.detail_menu.row_menu.as_deref() == Some(remove_id.as_str());
                    let menu = (!entries.is_empty()).then(|| {
                        let toggle = remove_id.clone();
                        let mut trigger = div().relative().child(
                            catalog_ui::icon_button(
                                theme,
                                ("plugin-row-menu", index),
                                crate::icons::MORE_HORIZONTAL,
                                "Plugin actions",
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let menu = &mut this.detail_menu.row_menu;
                                *menu = if menu.as_ref() == Some(&toggle) {
                                    None
                                } else {
                                    Some(toggle.clone())
                                };
                                cx.notify();
                            })),
                        );
                        if menu_open {
                            let mut card = popover::popover_card(&popup)
                                .w(px(220.))
                                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                    this.detail_menu.row_menu = None;
                                    cx.notify();
                                }));
                            for (key, glyph, title, danger, action) in entries {
                                let row_id = remove_id.clone();
                                let tenant = remove_tenant.clone();
                                let color = if danger { popup.danger } else { popup.text_muted };
                                card = card.child(
                                    popover::menu_row(&popup, false, format!("plugin-row-{key}-{index}"))
                                        .id((SharedString::from(format!("plugin-row-{key}")), index))
                                        .role(gpui::Role::MenuItem)
                                        .when(danger, |row| row.text_color(popup.danger))
                                        .child(crate::icons::icon(glyph).size(px(14.)).text_color(color))
                                        .child(title)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.detail_menu.row_menu = None;
                                            match action {
                                                Some(action) => this.row_action(action, &row_id, window, cx),
                                                None if key == "reconnect" => this.reconnect_connection(&row_id, window, cx),
                                                None => this.request(
                                                    methods::PLUGINS,
                                                    json!({"action":"disconnect","tenantId":tenant,"connectionId":row_id}),
                                                    cx,
                                                ),
                                            }
                                            cx.notify();
                                        })),
                                );
                            }
                            trigger = trigger.child(popover::anchored_menu_below_end(
                                format!("plugin-row-menu-{index}"),
                                card.into_any_element(),
                                None,
                            ));
                        }
                        trigger
                    });
                    let quick_id = remove_id.clone();
                    widgets::card_row(theme, index == 0)
                        .id(("plugin-connection", index))
                        .group(group.clone())
                        .flex_nowrap()
                        .gap(px(12.))
                        .child(catalog_ui::plugin_logo(
                            theme,
                            &connection.domain,
                            &connection.label,
                            32.,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::typography::ui_rems(crate::typography::TEXT_SM))
                                                .line_height(crate::typography::ui_rems(crate::typography::TEXT_SM + 4.))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme.text_strong)
                                                .child(SensitiveText::new(connection.label.clone())),
                                        )
                                        .children(owner)
                                        .children(status),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(crate::typography::ui_rems(crate::typography::TEXT_XS))
                                        .line_height(crate::typography::ui_rems(crate::typography::TEXT_XS + 4.))
                                        .text_color(theme.text_muted)
                                        .child(SensitiveText::new(description)),
                                ),
                        )
                        .when(connect, |row| {
                            row.child(
                                zuse_viewport::cloud_settings::kit::primary_button(
                                    ("plugin-row-connect", index),
                                    "Connect",
                                    !self.busy,
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.row_action(RowAction::Connect, &quick_id, window, cx)
                                })),
                            )
                        })
                        // Keep toggles aligned on rows without a menu.
                        .child(match menu {
                            Some(menu) => menu.into_any_element(),
                            None => div().size(px(28.)).flex_none().into_any_element(),
                        })
                        .child(
                            widgets::toggle_switch(
                                theme,
                                enabled,
                                format!("plugin-switch-{index}"),
                            )
                            .id(("toggle-plugin", index))
                            .cursor_pointer()
                            .tab_index(0)
                            .role(gpui::Role::Switch)
                            .aria_label(connection.label.clone())
                            .aria_toggled(if enabled {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .when(!manageable || locked && !enabled, |toggle| toggle.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if manageable && (enabled || !locked) {
                                    this.set_enabled(id.clone(), !enabled, cx)
                                }
                            })),
                        )
                        .into_any_element()
                }))
                .into_any_element()
        };
        let tenants: Vec<Value> = self.plugins.snapshot["tenants"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        // Organization workspaces are hidden for now (they return later as
        // their own feature); the engine's current tenant stays in effect.
        let workspaces = (SHOW_PLUGIN_WORKSPACES && tenants.len() > 1).then(|| {
            let current = self.plugins.snapshot["tenantId"].clone();
            widgets::group(
                theme,
                tr(cx, msg::chat::workspace_picker_workspace),
                tr(cx, msg::native::applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace),
            )
            .child(widgets::section_card(theme).mt_0().children(tenants.into_iter().enumerate().map(
                |(index, tenant)| {
                    let selected = tenant["id"] == current;
                    let id = tenant["id"].clone();
                    widgets::card_row(theme, index == 0)
                        .id(("plugin-tenant", index))
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_1()
                                .child(widgets::row_title(
                                    theme,
                                    tenant["name"].as_str().unwrap_or("Workspace").to_owned(),
                                )),
                        )
                        .when(selected, |row| {
                            row.child(crate::icons::icon(crate::icons::CHECK).size(px(14.)).text_color(theme.text_muted))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(
                                methods::SELECT_PLUGIN_WORKSPACE,
                                json!({"action":"list","tenantId":id}),
                                cx,
                            )
                        }))
                },
            )))
        });
        let status = self.render_status(theme, cx);
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .text_color(theme.text)
            .child(header)
            .children(status)
            .children(self.render_import(theme, cx))
            .child(
                widgets::group(theme, tr(cx, msg::settings::cloud_workspace_auth_ready), "")
                    .child(widgets::section_card(theme).mt_0().child(body)),
            )
            .children(workspaces)
            .into_any_element()
    }

    fn render_account(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use zuse_viewport::account_settings::{AccountCard, Colors, Event, Properties};
        if self.account_view.is_none() {
            let view = cx.new(|cx| AccountCard::new(window, cx));
            self.account_view_events = Some(cx.subscribe(&view, |this, _, event, cx| {
                match event {
                    Event::SignIn => this.request(methods::CLOUD_ACCOUNT_SIGN_IN, json!({}), cx),
                    Event::SignOut => this.request(methods::CLOUD_ACCOUNT_SIGN_OUT, json!({}), cx),
                    Event::DisplayName { account, value } => {
                        if this
                            .account
                            .user
                            .as_ref()
                            .is_none_or(|user| &user.id != account)
                        {
                            return;
                        }
                        crate::settings::update(
                            crate::settings::SavePolicy::Immediate,
                            cx,
                            |settings| settings.display_name = value.clone(),
                        );
                        cx.refresh_windows();
                    }
                }
                cx.notify();
            }));
            self.account_view = Some(view);
        }
        let mut status = serde_json::to_value(&self.account).unwrap_or_default();
        if let Some(error) = self.account_watch_error.as_ref().or(self.error.as_ref()) {
            status["error"] = json!(error);
        }
        let properties = Properties {
            status,
            display_name: crate::settings::current(cx).display_name,
            loaded: self.account_loaded || self.error.is_some(),
            available: self.state.read(cx).engine().is_some() && self.account_watch_error.is_none(),
            busy: self.busy,
            colors: Colors {
                text: theme.text,
                muted: theme.text_muted,
                frame: theme.settings_frame_bg(),
                background: theme.surface_card,
                border: theme.border,
                card_border: if theme.variant_id.as_ref() == "zuse-dark" {
                    gpui::white().opacity(0.08)
                } else {
                    theme.border
                },
                danger: zuse_viewport::settings_style::destructive_text(),
            },
        };
        let view = self.account_view.as_ref().unwrap();
        view.update(cx, |view, cx| view.set_properties(properties, cx));
        let account_view = view.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(account_view)
            .into_any_element()
    }
}

impl Render for PluginsCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        // The Zuse account card (General settings, onboarding) and hosted
        // plugins are cloud features; local-only builds render nothing.
        if !zuse_viewport::cloud_gate::enabled() {
            return div().into_any_element();
        }
        if self.account_only {
            return self.render_account(&theme, window, cx);
        }
        if self.state.read(cx).workspace_content_revoked {
            return div().p(px(16.)).child("You no longer have access to this workspace. Your personal settings are still here.").into_any_element();
        }
        if !self.signed_in() {
            let status = self.render_status(&theme, cx);
            return div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .text_color(theme.text)
                .child(
                    widgets::group(
                        &theme,
                        tr(cx, msg::native::hosted_plugins),
                        tr(cx, msg::native::plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat),
                    )
                    .when(self.locked(cx), |group| {
                        group.child(managed::lock(&theme, cx).px(px(10.)).pt(px(8.)))
                    })
                    .child(self.render_sign_in_card(&theme, cx)),
                )
                .children(status)
                .into_any_element();
        }
        self.render_installed(&theme, cx)
    }
}

/// The main-area Plugins page: the shared [`PluginsCard`] as a catalog.
pub struct PluginsPage {
    card: Entity<PluginsCard>,
    scroll: gpui::ScrollHandle,
    _card: Subscription,
}

struct SharedPluginsPage(Entity<PluginsPage>);
impl Global for SharedPluginsPage {}

impl PluginsPage {
    pub fn shared(state: Entity<AppState>, cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<SharedPluginsPage>() {
            return shared.0.clone();
        }
        let card = PluginsCard::shared(state, cx);
        let page = cx.new(|cx| Self {
            _card: cx.observe(&card, |_, _, cx| cx.notify()),
            card,
            scroll: gpui::ScrollHandle::new(),
        });
        cx.set_global(SharedPluginsPage(page.clone()));
        page
    }
}

impl Render for PluginsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = self.scroll.clone();
        self.card
            .update(cx, |card, cx| card.render_browse(&scroll, window, cx))
    }
}

/// Review fixtures: `signedout`, `empty`, or (default) three connections.
#[cfg(any(test, feature = "browser-fixture"))]
pub fn fixture_seed(state: Entity<AppState>, variant: &str, cx: &mut App) {
    let card = PluginsCard::shared(state, cx);
    let variant = variant.to_owned();
    card.update(cx, |card, cx| {
        card.fixture = true;
        card.watch = None;
        card.account_loaded = true;
        card.account = if variant == "signedout" {
            AccountStatus::default()
        } else {
            serde_json::from_value(
                json!({"user":{"id":"fixture","email":"alex@example.test","name":"Alex"}}),
            )
            .unwrap_or_default()
        };
        let connections = if variant == "empty" || variant == "signedout" {
            json!([])
        } else {
            json!([
                {"id":"c-linear","pluginId":"linear","label":"Linear","state":"connected","enabled":true},
                {"id":"c-sentry","pluginId":"sentry","label":"Sentry","state":"connected","enabled":true},
                {"id":"c-notion","pluginId":"notion","label":"Notion","state":"connected","enabled":false},
                {"id":"c-figma","pluginId":"figma","label":"Figma","state":"needs-auth","enabled":true},
            ])
        };
        card.plugins.snapshot =
            json!({"tenantId":"fixture","canManage":true,"connections":connections,
                "tenants":[{"id":"fixture","name":"Personal"},{"id":"org","name":"Fixture org"}]});
        cx.notify();
    });
}

/// Connected plugins offered by the composer's `@` menu, read from the app's
/// one shared plugins entity (created on first use so it starts loading).
pub(crate) fn connected_mention_plugins(
    state: Entity<AppState>,
    cx: &mut App,
) -> Vec<crate::composer::MentionPlugin> {
    let card = PluginsCard::shared(state, cx);
    mention_plugins(&card.read(cx).plugins.snapshot)
}

fn mention_plugins(snapshot: &Value) -> Vec<crate::composer::MentionPlugin> {
    let catalog = zuse_viewport::plugin_catalog::catalog(snapshot, "", false);
    let mut seen = std::collections::HashSet::new();
    let mut plugins = Vec::new();
    for row in snapshot["connections"].as_array().into_iter().flatten() {
        if row["state"] != "connected" || row["enabled"] == false {
            continue;
        }
        let Some(id) = row["pluginId"].as_str() else {
            continue;
        };
        let entry = catalog.iter().find(|entry| entry.id == id);
        let name = entry.map(|entry| entry.name.as_str()).unwrap_or(id);
        let domain = entry.map(|entry| entry.domain.as_str()).unwrap_or_default();
        let label = row["label"].as_str().unwrap_or(name).trim();
        for name in std::iter::once(name.to_owned()).chain(
            (!label.is_empty() && !label.eq_ignore_ascii_case(name))
                .then(|| format!("{name} · {label}")),
        ) {
            if seen.insert((id.to_owned(), name.clone())) {
                plugins.push(crate::composer::MentionPlugin {
                    id: id.to_owned(),
                    name,
                    domain: domain.to_owned(),
                });
            }
        }
    }
    plugins
}

#[cfg(test)]
mod mention_tests {
    use super::*;

    #[test]
    fn installed_plugins_and_connected_apps_use_names_and_keep_custom_servers() {
        let rows = mention_plugins(
            &json!({"catalog":[{"id":"posthog","name":"PostHog","description":"Analytics","domain":"posthog.com","category":"analytics","featured":false}],"connections":[
                {"pluginId":"posthog","label":"Production","state":"connected"},
                {"pluginId":"posthog","label":"Production","state":"connected"},
                {"pluginId":"posthog","label":"Disabled","state":"connected","enabled":false},
                {"pluginId":"posthog","label":"Expired","state":"needs-auth"},
                {"pluginId":"custom-server","label":"Reports","state":"connected"}
            ]}),
        );
        assert_eq!(
            rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            [
                "PostHog",
                "PostHog · Production",
                "custom-server",
                "custom-server · Reports"
            ]
        );
        assert_eq!(rows[1].id, "posthog");
    }
}

/// The pending attempt's https sign-in page, if it hasn't been opened yet.
/// The snapshot's "Reconnect your plugins" list; empty once dismissed.
fn moved_plugins(snapshot: &Value, dismissed: bool) -> Vec<zuse_protocol::plugins::MovedPlugin> {
    if dismissed {
        return Vec::new();
    }
    serde_json::from_value(snapshot["moved"].clone()).unwrap_or_default()
}

fn attempt_to_open(
    attempt: &Value,
    opened: Option<&str>,
    fixture_origin: Option<&str>,
) -> Option<(String, String)> {
    let id = attempt["id"].as_str()?;
    let url = attempt["authorizationUrl"].as_str()?;
    let parsed = url::Url::parse(url).ok()?;
    let loopback_fixture = fixture_origin
        .and_then(|origin| url::Url::parse(origin).ok())
        .is_some_and(|origin| origin.origin() == parsed.origin())
        && parsed.scheme() == "http"
        && match parsed.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
    (attempt["state"] == "pending"
        && (parsed.scheme() == "https" || loopback_fixture)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && opened != Some(id))
    .then(|| (id.to_owned(), url.to_owned()))
}

#[cfg(test)]
mod attempt_open_tests {
    use super::attempt_to_open;
    use serde_json::json;

    #[test]
    fn never_opens_finished_missing_or_unsafe_links() {
        for attempt in [
            json!({"id":"a1","state":"connected","authorizationUrl":"https://x.example"}),
            json!({"id":"a1","state":"pending","authorizationUrl":null}),
            json!({"id":"a1","state":"pending","authorizationUrl":"http://x.example"}),
            json!({}),
        ] {
            assert_eq!(attempt_to_open(&attempt, None, None), None);
        }
    }

    #[test]
    fn opens_http_only_at_the_configured_loopback_fixture() {
        let attempt = json!({"id":"a1","state":"pending",
            "authorizationUrl":"http://127.0.0.1:18741/plugin/authorize"});
        assert!(attempt_to_open(&attempt, None, Some("http://127.0.0.1:18741")).is_some());
        assert!(attempt_to_open(&attempt, None, Some("http://127.0.0.1:18742")).is_none());
        assert!(attempt_to_open(&attempt, Some("a1"), Some("http://127.0.0.1:18741")).is_none());
        let foreign = json!({"id":"a1","state":"pending","authorizationUrl":"http://x.example"});
        assert!(attempt_to_open(&foreign, None, Some("http://x.example")).is_none());
    }
}

#[cfg(test)]
mod content_revocation_tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    #[gpui::test]
    fn confirmed_content_revocation_clears_workspace_integrations_but_preserves_personal_account(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_base::init(cx);
            cx.set_global(Theme::default());
        });
        let (card, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(|_| AppState::new());
            let mut card = PluginsCard::new(state, cx);
            card.fixture = true;
            card
        });
        card.update(cx,|card,cx|{
            card.account=serde_json::from_value(json!({"user":{"id":"actor","email":"actor@example.test","name":"Actor"}})).unwrap();card.account_loaded=true;
            card.plugins.snapshot=json!({"tenantId":"org","connections":[{"id":"private","label":"Private integration"}]});
            card.sync_content_access(cx);assert_eq!(card.plugins.snapshot["tenantId"],"org");
            card.state.update(cx,|state,_|state.workspace_content_revoked=true);let epoch=card.epoch;
            card.sync_content_access(cx);assert!(card.plugins.snapshot.is_null());assert!(card.epoch>epoch);
            assert_eq!(card.account.user.as_ref().unwrap().id,"actor");assert!(card.account_loaded);assert!(card.setup.is_none());assert!(card.poll.is_none());assert!(card.action.is_none());
            card.state.update(cx,|state,_|state.workspace_content_revoked=false);card.sync_content_access(cx);assert!(card.plugins.snapshot.is_null());
        });
    }
}
