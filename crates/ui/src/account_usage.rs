//! The composer toolbar's usage indicator: one ring between the model pill
//! and the send key. Hovering or clicking it opens one glass card with the
//! context window ([`crate::context_usage`]) above the plan usage of the
//! session harness's live account: each rate-limit window with its meter and
//! reset, then the harness's other accounts. Clicking one switches to it, the
//! same `ActivateAgentAccount` Settings → Accounts runs. Both views share
//! [`AccountsSnapshotCache`], so a switch in either shows up in the other.
use crate::tooltip::TooltipExt as _;
use std::time::{Duration, Instant};

use gpui::{
    Context, Entity, IntoElement, Render, SharedString, Subscription, Task, Window, div,
    prelude::*, px,
};
use zuse_protocol::{AgentAccount, AgentAccountsSnapshot, HarnessId};
use zuse_rpc::methods;
use zuse_viewport::privacy::SensitiveText;

mod compact;
pub(crate) use compact::{CompactChat, CompactOffer};

use crate::popover;
use crate::settings::accounts::{
    self, AccountsKey, AccountsSnapshotCache, UsageLevel, reports_usage, signs_in, usage_level,
};
use crate::settings::widgets;
use crate::state::AppState;
use crate::theme::Theme;

/// Forced probes hit the provider; the engine throttles them too, but the
/// ring re-probes on every hover, so don't even ask more often than this.
const FORCE_MIN_INTERVAL: Duration = Duration::from_secs(30);
/// Background re-probe while a composer is alive: usage moves as turns run.
const POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// How long a hover-opened card outlives the pointer leaving ring and card.
const HOVER_CLOSE_GRACE: Duration = Duration::from_millis(160);

/// The binding limit: the most-used window of the account. Pure.
pub fn used_fraction(account: &AgentAccount) -> Option<f32> {
    account
        .usage_windows
        .iter()
        .map(|window| window.used_fraction.clamp(0.0, 1.0))
        .reduce(f32::max)
}

/// Emitted when the user clicks an account in the usage popover to use it
/// for the current chat or new-chat draft (for per-chat isolated harnesses).
pub struct SelectAccount {
    pub harness: HarnessId,
    pub account_id: String,
}

impl gpui::EventEmitter<SelectAccount> for AccountUsage {}

/// The harness's selected account (by per-chat id), falling back to its live
/// active account, else the first account for that harness. Pure.
pub fn selected_account<'a>(
    snapshot: &'a AgentAccountsSnapshot,
    harness: HarnessId,
    selected_id: Option<&str>,
) -> Option<&'a AgentAccount> {
    if let Some(id) = selected_id
        && let Some(account) = snapshot
            .accounts
            .iter()
            .find(|account| account.harness == harness && account.id == id)
    {
        return Some(account);
    }
    active_account(snapshot, harness).or_else(|| {
        snapshot
            .accounts
            .iter()
            .find(|account| account.harness == harness)
    })
}

/// The harness's live account, when it reports usage. Pure.
pub fn active_account(
    snapshot: &AgentAccountsSnapshot,
    harness: HarnessId,
) -> Option<&AgentAccount> {
    snapshot
        .accounts
        .iter()
        .find(|account| account.harness == harness && account.active)
}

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

fn account_labels(accounts: &[AgentAccount]) -> Vec<String> {
    let short: Vec<String> = accounts.iter().map(account_short_label).collect();
    let unique = short
        .iter()
        .enumerate()
        .all(|(i, tag)| !tag.is_empty() && !short[..i].contains(tag));
    if unique {
        return short;
    }
    accounts
        .iter()
        .map(|account| {
            account
                .email
                .as_deref()
                .map(zuse_protocol::presentation::masked_email)
                .or_else(|| account.display_name.clone())
                .unwrap_or_else(|| account.id.clone())
        })
        .collect()
}

/// Loads (and switches) the accounts of the composer's target device.
pub struct AccountUsage {
    state: Entity<AppState>,
    /// `None` = the computer `state` is connected to.
    target: Option<String>,
    owner: Option<String>,
    harness: Option<HarnessId>,
    selected_account_id: Option<String>,
    /// Once any list has been asked for the current target.
    loaded: bool,
    last_forced: Option<Instant>,
    error: Option<SharedString>,
    load_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    popup: popover::Popup<()>,
    /// Opened by a click: stays up until clicked again or away.
    pinned: bool,
    trigger_hovered: bool,
    card_hovered: bool,
    hover_close: Option<Task<()>>,
    /// Whether the toolbar shows the ring at all (not in side chats).
    visible: bool,
    /// Whether the open chat is worth compacting now.
    compact: Option<CompactOffer>,
    _poll: Task<()>,
    _cache: Subscription,
    _state: Subscription,
    _context_usage: Subscription,
}

impl AccountUsage {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                if this
                    .update(cx, |usage, cx| {
                        if usage.harness.is_some() {
                            usage.load(true, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let owner = state.read(cx).cloud_user_id().map(str::to_owned);
        Self {
            _state: cx.observe(&state, |usage: &mut Self, state, cx| {
                let owner = state.read(cx).cloud_user_id().map(str::to_owned);
                if owner != usage.owner {
                    usage.owner = owner;
                    usage.loaded = false;
                    usage.last_forced = None;
                    usage.error = None;
                    usage.load_task = None;
                    usage.action_task = None;
                    usage.popup = Default::default();
                }
                cx.notify();
            }),
            _context_usage: cx.subscribe(
                &state,
                |_, state, event: &crate::state::ContextUsageChanged, cx| {
                    if state.read(cx).selected_chat.as_deref() == Some(event.doc_id.as_str()) {
                        cx.notify();
                    }
                },
            ),
            state,
            target: None,
            owner,
            harness: None,
            selected_account_id: None,
            loaded: false,
            last_forced: None,
            error: None,
            load_task: None,
            action_task: None,
            popup: popover::Popup::default(),
            pinned: false,
            trigger_hovered: false,
            card_hovered: false,
            hover_close: None,
            visible: true,
            compact: None,
            _poll: poll,
            // Settings → Accounts writes the same cache.
            _cache: cx.observe_global::<AccountsSnapshotCache>(|_, cx| cx.notify()),
        }
    }

    /// Point at the session's harness, selected account, and device; loads on
    /// first sight of a device. Cheap enough to call every render.
    pub fn track(
        &mut self,
        harness: Option<HarnessId>,
        selected_account_id: Option<String>,
        target: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let harness = harness.filter(|h| signs_in(*h) && reports_usage(*h));
        self.harness = harness;
        self.selected_account_id = selected_account_id;
        if self.target != target {
            self.target = target;
            self.loaded = false;
            self.last_forced = None;
            self.error = None;
        }
        if harness.is_some() && !self.loaded {
            self.loaded = true;
            self.load(true, cx);
        }
    }

    /// Hide the ring (and close its card) where usage doesn't apply.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            if !visible {
                self.dismiss(cx);
            }
            cx.notify();
        }
    }

    fn cache_key(&self, cx: &gpui::App) -> AccountsKey {
        AccountsSnapshotCache::key(self.state.read(cx), self.target.as_deref())
    }

    fn snapshot<'a>(&self, cx: &'a gpui::App) -> Option<&'a AgentAccountsSnapshot> {
        cx.try_global::<AccountsSnapshotCache>()?
            .0
            .get(&self.cache_key(cx))
    }

    fn params(&self, mut value: serde_json::Value) -> serde_json::Value {
        if let (Some(target), Some(object)) = (&self.target, value.as_object_mut()) {
            object.insert("targetDeviceId".into(), serde_json::json!(target));
        }
        value
    }

    /// Plain list first when nothing is cached (the engine's persisted usage
    /// paints at once), then the forced probe replaces it.
    fn load(&mut self, force_usage: bool, cx: &mut Context<Self>) {
        if force_usage {
            if self
                .last_forced
                .is_some_and(|at| at.elapsed() < FORCE_MIN_INTERVAL)
            {
                return;
            }
            self.last_forced = Some(Instant::now());
        }
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let key = self.cache_key(cx);
        let paint_first = force_usage && self.snapshot(cx).is_none();
        let plain = self.params(serde_json::json!({ "forceUsage": false }));
        let params = self.params(serde_json::json!({ "forceUsage": force_usage }));
        self.load_task = Some(cx.spawn(async move |this, cx| {
            let fetch = |params: serde_json::Value| {
                let engine = engine.clone();
                async move {
                    engine
                        .client()
                        .call(methods::LIST_AGENT_ACCOUNTS, params)
                        .await
                        .ok()
                        .and_then(|value| {
                            serde_json::from_value::<AgentAccountsSnapshot>(value).ok()
                        })
                }
            };
            let store = |snapshot: AgentAccountsSnapshot, cx: &mut gpui::AsyncApp| {
                let key = key.clone();
                this.update(cx, |usage, cx| {
                    if usage.cache_key(cx) != key {
                        return;
                    }
                    cx.default_global::<AccountsSnapshotCache>()
                        .0
                        .insert(key, snapshot);
                })
                .ok();
            };
            if paint_first && let Some(snapshot) = fetch(plain).await {
                store(snapshot, cx);
            }
            if let Some(snapshot) = fetch(params).await {
                store(snapshot, cx);
            }
        }));
    }

    /// A chat has just run into a plan limit, which its computer counted:
    /// show that, without asking any provider.
    pub fn show_limit(&mut self, cx: &mut Context<Self>) {
        // A list still on its way will say so too.
        if self.load_task.as_ref().is_none_or(Task::is_ready) {
            self.load(false, cx);
        }
    }

    /// Switch optimistically, like Settings → Accounts: the rows flip at once
    /// and the engine's reply replaces them; a refusal restores the list.
    fn switch(&mut self, account: &AgentAccount, cx: &mut Context<Self>) {
        let Some(engine) = self.state.read(cx).engine().cloned() else {
            return;
        };
        let key = self.cache_key(cx);
        let cache = &mut cx.default_global::<AccountsSnapshotCache>().0;
        let previous = cache.get(&key).cloned();
        if let Some(snapshot) = cache.get_mut(&key) {
            // Per-provider agents keep one live login per provider: only the
            // switched-to row's group changes.
            accounts::mark_switched(snapshot, account);
        }
        self.error = None;
        let params = self.params(serde_json::json!({
            "id": account.id,
            "accountId": account.id,
            "harness": account.harness,
        }));
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let result = engine
                .client()
                .call(methods::ACTIVATE_AGENT_ACCOUNT, params)
                .await;
            this.update(cx, |usage, cx| {
                if usage.cache_key(cx) != key {
                    return;
                }
                match result.map(serde_json::from_value::<AgentAccountsSnapshot>) {
                    Ok(Ok(snapshot)) => {
                        cx.default_global::<AccountsSnapshotCache>()
                            .0
                            .insert(key, snapshot);
                        crate::pickers::agent_accounts_changed(cx);
                    }
                    Ok(Err(_)) => usage.load(false, cx),
                    Err(err) => {
                        if let Some(previous) = previous {
                            cx.default_global::<AccountsSnapshotCache>()
                                .0
                                .insert(key, previous);
                        }
                        usage.error = Some(err.to_string().into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The ring's reading: the selected account's most-used window, when the
    /// harness has an account with usage to show.
    fn fraction(&self, cx: &gpui::App) -> Option<f32> {
        used_fraction(selected_account(
            self.snapshot(cx)?,
            self.harness?,
            self.selected_account_id.as_deref(),
        )?)
    }

    /// Open the card from a hover: it closes again once the pointer leaves
    /// both the ring and the card.
    fn hover_open(&mut self, cx: &mut Context<Self>) {
        self.hover_close = None;
        if self.popup.is_open() {
            return;
        }
        // Opening the card is the moment someone cares: re-probe.
        self.load(true, cx);
        self.popup.open(());
        cx.notify();
    }

    /// A trigger click pins the card open (it stays up after the pointer
    /// leaves), or closes a pinned card.
    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.popup.is_open() && self.pinned {
            self.dismiss(cx);
            return;
        }
        if !self.popup.is_open() {
            self.load(true, cx);
        }
        self.pinned = true;
        self.hover_close = None;
        self.popup.open(());
        cx.notify();
    }

    /// After a short grace, close a hover-opened card the pointer has left;
    /// the grace carries the pointer across the gap between ring and card.
    fn schedule_hover_close(&mut self, cx: &mut Context<Self>) {
        if self.pinned || !self.popup.is_open() {
            return;
        }
        self.hover_close = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_CLOSE_GRACE).await;
            this.update(cx, |usage, cx| {
                if !usage.pinned && !usage.trigger_hovered && !usage.card_hovered {
                    usage.dismiss(cx);
                }
            })
            .ok();
        }));
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.pinned = false;
        self.card_hovered = false;
        self.hover_close = None;
        if self.popup.begin_close() {
            popover::reap_popup(cx, |usage: &mut Self| &mut usage.popup);
        }
        cx.notify();
    }

    /// Review fixtures: this device's accounts for the session's harness —
    /// a live one with session and weekly windows, and one to switch to.
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_seed(&mut self, cx: &mut Context<Self>) {
        let harness = self.harness.unwrap_or(HarnessId::ClaudeCode);
        let now = chrono::Utc::now();
        let account = |id: &str, email: &str, active: bool, windows: serde_json::Value| {
            serde_json::from_value::<AgentAccount>(serde_json::json!({
                "id": id, "harness": harness, "email": email, "planLabel": "Max",
                "active": active, "switchable": true, "usageWindows": windows,
            }))
            .unwrap()
        };
        let snapshot = AgentAccountsSnapshot {
            accounts: vec![
                account(
                    "fixture-work",
                    "alex@example.test",
                    true,
                    serde_json::json!([
                        {"label": "Session", "usedFraction": 0.38, "resetsAt": now + chrono::Duration::hours(3)},
                        {"label": "Weekly", "usedFraction": 0.12, "resetsAt": now + chrono::Duration::days(4)},
                    ]),
                ),
                account(
                    "fixture-home",
                    "sam@example.test",
                    false,
                    serde_json::json!([
                        {"label": "Session", "usedFraction": 0.05, "resetsAt": null},
                    ]),
                ),
            ],
            warnings: Vec::new(),
        };
        let key = self.cache_key(cx);
        cx.default_global::<AccountsSnapshotCache>()
            .0
            .insert(key, snapshot);
        cx.notify();
    }

    /// Review fixtures: show the card pinned open.
    #[cfg(feature = "browser-fixture")]
    pub fn fixture_open(&mut self, cx: &mut Context<Self>) {
        self.pinned = true;
        self.popup.open(());
        cx.notify();
    }

    /// The plan-usage section: renders every connected account for the harness
    /// simultaneously with full rate-limit meters. Clicking an account selects
    /// it for this chat/draft (or activates it for non-isolated harnesses).
    fn plan_section(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let harness = self.harness?;
        let snapshot = self.snapshot(cx)?;
        let mut accounts: Vec<AgentAccount> = accounts::provider_accounts(snapshot, harness)
            .into_iter()
            .cloned()
            .collect();
        if accounts.is_empty() && self.error.is_none() {
            return None;
        }
        let current_id = selected_account(snapshot, harness, self.selected_account_id.as_deref())
            .map(|account| account.id.clone());
        // Put the currently selected account first, then the globally active one.
        accounts.sort_by_key(|account| {
            if current_id.as_deref() == Some(account.id.as_str()) {
                0
            } else if account.active {
                1
            } else {
                2
            }
        });
        let multi = accounts.len() > 1;
        let labels = account_labels(&accounts);
        let now = chrono::Utc::now();
        let per_chat_isolated = matches!(harness, HarnessId::ClaudeCode | HarnessId::Codex);

        let mut container = div().flex().flex_col();
        for (ix, (account, short_label)) in accounts.into_iter().zip(labels).enumerate() {
            let is_selected = current_id.as_deref() == Some(account.id.as_str());
            let title = if multi {
                format!("{} · {short_label}", accounts::provider_name(harness))
            } else {
                accounts::provider_name(harness).to_owned()
            };
            let right_meta = if multi && is_selected {
                account
                    .plan_label
                    .as_deref()
                    .map(|plan| format!("{plan} · Active"))
                    .unwrap_or_else(|| "Active".into())
            } else {
                account
                    .plan_label
                    .clone()
                    .or_else(|| {
                        (!multi)
                            .then(|| {
                                account
                                    .email
                                    .as_deref()
                                    .map(zuse_protocol::presentation::masked_email)
                            })
                            .flatten()
                    })
                    .unwrap_or_default()
            };
            let mut section = crate::context_usage::section(theme)
                .id(("account-usage-section", ix))
                .when(ix > 0, |el| {
                    el.border_t_1().border_color(theme.border.opacity(0.6))
                })
                .child(crate::context_usage::title_row(title, right_meta, theme));

            for window in &account.usage_windows {
                let used = window.used_fraction.clamp(0.0, 1.0);
                let reset = accounts::format_reset(window.resets_at, now)
                    .map(|reset| reset.trim_start_matches("resets ").to_owned())
                    .unwrap_or_else(|| "Unknown".into());
                section = section.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(crate::context_usage::value_row(
                            window.label.clone(),
                            format!("{:.0}% left", (1.0 - used) * 100.0),
                            theme.text,
                        ))
                        .child(crate::context_usage::dither_meter(
                            used as f64,
                            usage_level(used) != UsageLevel::Normal,
                            theme,
                        ))
                        .child(crate::context_usage::value_row(
                            "Resets",
                            reset,
                            theme.text_muted.opacity(0.7),
                        )),
                );
            }
            if account.usage_windows.is_empty() {
                let note = account
                    .usage_error
                    .clone()
                    .unwrap_or_else(|| "Usage unavailable".into());
                section = section.child(
                    div()
                        .text_color(theme.text_muted.opacity(0.7))
                        .child(SensitiveText::new(note)),
                );
            } else if accounts::usage_is_old(&account, now) {
                // The meters are the last good check: say when that was, and
                // why there is no newer one.
                let warning = theme.warning;
                section = section
                    .children(account.usage_error.clone().map(|reason| {
                        div()
                            .text_size(px(11.0))
                            .text_color(warning)
                            .child(SensitiveText::new(reason))
                    }))
                    .children(accounts::usage_age(&account, now).map(|age| {
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted.opacity(0.7))
                            .child(SharedString::from(age))
                    }));
            }
            if multi && !is_selected && account.switchable {
                let target_account = account.clone();
                section = section
                    .cursor_pointer()
                    .hover(|el| el.bg(theme.muted_fill().opacity(0.45)))
                    .tip("Click to use this account")
                    .on_click(cx.listener(move |usage, _, _, cx| {
                        if per_chat_isolated {
                            usage.selected_account_id = Some(target_account.id.clone());
                            cx.emit(SelectAccount {
                                harness: target_account.harness,
                                account_id: target_account.id.clone(),
                            });
                            cx.notify();
                        } else {
                            usage.switch(&target_account, cx);
                        }
                    }));
            }
            container = container.child(section);
        }

        Some(container.children(self.error.clone().map(|error| {
            div()
                .px(px(14.0))
                .pb(px(10.0))
                .text_size(px(12.0))
                .text_color(theme.danger)
                .child(SensitiveText::new(error))
        })))
    }

    /// The usage card: the context window, then plan usage, in one glass
    /// surface.
    fn card(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = &Theme::of(cx).for_popup();
        let context =
            crate::context_usage::context_section(self.state.read(cx).context_usage, theme, cx);
        let has_context = context.is_some();
        let plan = self.plan_section(theme, cx);
        let has_usage = has_context || plan.is_some();
        let compact = self.compact_section(theme, cx);
        popover::popover_card_flush(theme)
            .id("composer-usage-card")
            .w(px(if compact.is_some() {
                crate::context_usage::WIDE_CARD_WIDTH
            } else {
                crate::context_usage::CARD_WIDTH
            }))
            .flex()
            .flex_col()
            .gap(px(0.0))
            .on_hover(cx.listener(|usage, hovered: &bool, _, cx| {
                usage.card_hovered = *hovered;
                if *hovered {
                    usage.hover_close = None;
                } else {
                    usage.schedule_hover_close(cx);
                }
            }))
            .children(context)
            .children(plan.map(|plan| {
                plan.when(has_context, |plan| {
                    plan.border_t_1().border_color(theme.border.opacity(0.6))
                })
            }))
            .children(compact.map(|compact| {
                compact.when(has_usage, |compact| {
                    compact.border_t_1().border_color(theme.border.opacity(0.6))
                })
            }))
    }
}

/// The composer toolbar's usage ring: context occupancy when the harness
/// reports a window, the live account's binding limit otherwise. Hover or
/// click opens one card with both.
impl Render for AccountUsage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let context = self.state.read(cx).context_usage;
        let account = self.fraction(cx);
        let mounted = self.popup.get().is_some();
        if !self.visible
            || (!crate::context_usage::has_window(context)
                && account.is_none()
                && self.compact.is_none()
                && !mounted)
        {
            return div().into_any_element();
        }
        let fraction = match crate::context_usage::reading(context) {
            Some(reading) => reading.fraction.map(|fraction| fraction as f32),
            None => account,
        };
        let high = crate::context_usage::is_high(context)
            || account.is_some_and(|used| usage_level(used) != UsageLevel::Normal);
        let ring = if self.compact.is_some() {
            self.compact_pill(fraction, high, mounted, &theme, cx)
        } else {
            crate::context_usage::ring_button(fraction, high, mounted, &theme)
        };
        let ring = ring
            .relative()
            // Its own gap to the send key, so an absent ring leaves none.
            .mr(px(crate::composer::ACTION_PRIMARY_GAP))
            .on_hover(cx.listener(|usage, hovered: &bool, _, cx| {
                usage.trigger_hovered = *hovered;
                if *hovered {
                    usage.hover_open(cx);
                } else {
                    usage.schedule_hover_close(cx);
                }
            }))
            .on_click(cx.listener(|usage, _, _, cx| usage.toggle(cx)));
        if !mounted {
            return ring.into_any_element();
        }
        let card = self
            .card(cx)
            .on_mouse_down_out(cx.listener(|usage, _, _, cx| {
                // A press on the ring itself is the ring's click to handle.
                if !usage.trigger_hovered {
                    usage.dismiss(cx);
                }
            }))
            .into_any_element();
        ring.child(popover::anchored_menu_above_end(
            "composer-usage-menu",
            card,
            self.popup.closing_since(),
        ))
        .into_any_element()
    }
}
