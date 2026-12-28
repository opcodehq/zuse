//! Settings → Shortcuts (feature-inventory §1.4): a table of the rebindable
//! bindings — click a combo to record (Esc cancels), live conflict detection,
//! per-row Reset and Restore defaults. Changes emit [`ShortcutsEvent`]; the
//! shell persists them and re-applies the app keymap.

use crate::localization::message as tr;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Keystroke, SharedString, Window, div, prelude::*,
    px,
};
use zuse_i18n::messages as msg;

use crate::appshots::{AppshotCapabilities, AppshotDestination};
use crate::popover::{self, ScrollRailHost};

#[path = "appshots.rs"]
mod appshots_page;
#[path = "general.rs"]
mod general_page;
use crate::settings::{
    ComposerSendBehavior, KeymapConfig, PullRequestDestination, SavePolicy, ShortcutId,
    combo_from_keystroke, display_combo,
};
use crate::settings::{managed, widgets};
use crate::state::AppState;
use crate::theme::Theme;

/// Outcome of one keystroke while recording. Pure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOutcome {
    /// Esc — abandon recording, keep the old combo.
    Cancelled,
    /// A bare modifier (or unusable key) — stay recording.
    Ignored,
    /// A full combo landed.
    Set(String),
}

pub fn record_key(key: &str, ctrl: bool, alt: bool, shift: bool, cmd: bool) -> RecordOutcome {
    if key.eq_ignore_ascii_case("escape") {
        return RecordOutcome::Cancelled;
    }
    match combo_from_keystroke(ctrl, alt, shift, cmd, key) {
        Some(combo) => RecordOutcome::Set(combo),
        None => RecordOutcome::Ignored,
    }
}

#[derive(Debug, Clone)]
pub enum ShortcutsEvent {
    /// The keymap changed — persist + re-apply.
    KeymapChanged(KeymapConfig),
    /// The Escape fallback changed — persist it locally.
    EscapeStopsActiveAgentChanged(bool),
    /// The composer send behavior changed — persist + re-apply.
    ComposerSendBehaviorChanged(ComposerSendBehavior),
    QuitGestureChanged,
    /// "Take the tour" in General: replay the guided tour.
    ReplayTour,
    AppshotsChanged {
        enabled: bool,
        sound_enabled: bool,
        destination: AppshotDestination,
    },
}

pub struct ShortcutsPage {
    analytics: Entity<super::analytics::AnalyticsCard>,
    usage_resume: Entity<super::usage_resume::UsageResumeCard>,
    pub(crate) keep_awake: Entity<super::keep_awake::KeepAwakeCard>,
    appshots_page: bool,
    general_page: bool,
    general_account: Entity<crate::settings::plugins::PluginsCard>,
    general_updates_focus: FocusHandle,
    release_channel_select: widgets::SelectState,
    completion_preset_select: widgets::SelectState,
    appshots_focus_pending: bool,
    scroll: crate::settings::widgets::PageScroll,
    /// Working copy (kept in sync with the shell via change events).
    keymap: KeymapConfig,
    escape_stops_active_agent: bool,
    composer_send_behavior: ComposerSendBehavior,
    recording: Option<ShortcutId>,
    recording_blur: Option<gpui::Subscription>,
    recording_interceptor: Option<gpui::Subscription>,
    /// A rejected record attempt ("{Combo} is already assigned to {label}.") —
    /// conflicts never persist; they're refused at record time, as in zuse.
    conflict_notice: Option<SharedString>,
    focus: FocusHandle,
    appshots_enabled: bool,
    appshot_sound_enabled: bool,
    appshot_destination: AppshotDestination,
    appshot_capabilities: AppshotCapabilities,
    send_select: widgets::SelectState,
    quit_select: widgets::SelectState,
    pull_request_destination_select: widgets::SelectState,
    destination_select: widgets::SelectState,
    capture_access_prompted: bool,
    semantic_access_prompted: bool,
    /// Settings → General's thread naming card (its own title-bound picker).
    thread_naming: Entity<crate::settings::thread_naming::ThreadNamingCard>,
    worktrees: Entity<super::worktrees::WorktreeSettingsCard>,
    state: Entity<AppState>,
}

impl EventEmitter<ShortcutsEvent> for ShortcutsPage {}

impl ShortcutsPage {
    pub fn new(
        state: Entity<AppState>,
        keymap: KeymapConfig,
        escape_stops_active_agent: bool,
        composer_send_behavior: ComposerSendBehavior,
        appshots_enabled: bool,
        appshot_sound_enabled: bool,
        appshot_destination: AppshotDestination,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|_, _| crate::appshots::set_recording(false))
            .detach();
        Self {
            analytics: cx.new(|cx| super::analytics::AnalyticsCard::new(state.clone(), cx)),
            usage_resume: cx.new(|cx| super::usage_resume::UsageResumeCard::new(state.clone(), cx)),
            keep_awake: cx.new(|_| Default::default()),
            appshots_page: false,
            general_page: false,
            general_updates_focus: cx.focus_handle().tab_stop(true),
            release_channel_select: Default::default(),
            completion_preset_select: Default::default(),
            appshots_focus_pending: false,
            scroll: crate::settings::widgets::PageScroll::default(),
            keymap,
            escape_stops_active_agent,
            composer_send_behavior,
            recording: None,
            recording_blur: None,
            recording_interceptor: None,
            conflict_notice: None,
            focus: cx.focus_handle(),
            appshots_enabled,
            appshot_sound_enabled,
            appshot_destination,
            appshot_capabilities: crate::appshots::capabilities(),
            send_select: widgets::SelectState::default(),
            quit_select: widgets::SelectState::default(),
            pull_request_destination_select: widgets::SelectState::default(),
            destination_select: widgets::SelectState::default(),
            capture_access_prompted: false,
            semantic_access_prompted: false,
            thread_naming: {
                let state = state.clone();
                cx.new(|cx| crate::settings::thread_naming::ThreadNamingCard::new(state, cx))
            },
            worktrees: cx.new(|cx| super::worktrees::WorktreeSettingsCard::new(state.clone(), cx)),
            general_account: cx
                .new(|cx| crate::settings::plugins::PluginsCard::account(state.clone(), cx)),
            state,
        }
    }

    pub fn show_appshots(&mut self, appshots: bool) {
        self.show_section(appshots, false);
    }

    pub fn show_section(&mut self, appshots: bool, general: bool) {
        if self.appshots_page != appshots || self.general_page != general {
            self.stop_recording();
            self.conflict_notice = None;
            self.appshots_page = appshots;
            self.general_page = general;
            self.appshots_focus_pending = appshots;
            // One scroll state serves these pages — rewind it so each opens
            // at the top instead of where the other was left.
            self.scroll.reset();
            if appshots {
                self.appshot_capabilities = crate::appshots::capabilities();
            }
        }
    }

    fn start_recording(&mut self, id: ShortcutId, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = Some(id);
        crate::appshots::set_recording(true);
        let page = cx.entity().downgrade();
        // Bound actions run before Div key listeners. Intercept first so a
        // conflicting chord is recorded/refused instead of running its action.
        self.recording_interceptor = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let _ = page.update(cx, |page, cx| {
                if page.focus.is_focused(window) {
                    page.record_keystroke(&event.keystroke, cx);
                }
            });
        }));
        self.recording_blur = Some(cx.on_blur(&self.focus, window, |this, _, cx| {
            this.stop_recording();
            cx.notify();
        }));
        self.conflict_notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn stop_recording(&mut self) {
        self.recording = None;
        self.recording_blur = None;
        self.recording_interceptor = None;
        crate::appshots::set_recording(false);
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        cx.emit(ShortcutsEvent::KeymapChanged(self.keymap.clone()));
        cx.notify();
    }

    fn set_escape_stops_active_agent(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.escape_stops_active_agent != enabled {
            self.escape_stops_active_agent = enabled;
            cx.emit(ShortcutsEvent::EscapeStopsActiveAgentChanged(enabled));
            cx.notify();
        }
    }

    fn set_quit_gesture(&mut self, gesture: crate::settings::QuitGesture, cx: &mut Context<Self>) {
        crate::settings::update(SavePolicy::Debounced, cx, |settings| {
            settings.quit_gesture = gesture;
        });
        cx.emit(ShortcutsEvent::QuitGestureChanged);
        cx.notify();
    }

    fn set_composer_send_behavior(
        &mut self,
        behavior: ComposerSendBehavior,
        cx: &mut Context<Self>,
    ) {
        if self.composer_send_behavior != behavior {
            self.composer_send_behavior = behavior;
            self.conflict_notice = None;
            cx.emit(ShortcutsEvent::ComposerSendBehaviorChanged(behavior));
            cx.notify();
        }
    }

    fn commit_appshots(&self, cx: &mut Context<Self>) {
        cx.emit(ShortcutsEvent::AppshotsChanged {
            enabled: self.appshots_enabled,
            sound_enabled: self.appshot_sound_enabled,
            destination: self.appshot_destination,
        });
    }

    fn record_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let Some(recording) = self.recording else {
            return;
        };
        let mods = &keystroke.modifiers;
        match record_key(
            &keystroke.key,
            mods.control,
            mods.alt,
            mods.shift,
            mods.platform,
        ) {
            RecordOutcome::Cancelled => {
                self.stop_recording();
                cx.notify();
            }
            RecordOutcome::Ignored => {}
            RecordOutcome::Set(combo) => {
                self.stop_recording();
                self.conflict_notice =
                    refusal(&self.keymap, self.composer_send_behavior, recording, &combo);
                if self.conflict_notice.is_none() {
                    self.keymap.set(recording, combo);
                    self.commit(cx);
                }
                cx.notify();
            }
        }
        cx.stop_propagation();
    }

    /// One shortcut row: label left, Reset when customized, and
    /// the click-to-record combo chip (recording inverts it to
    /// white-on-black). `ix` is the id's position in [`ShortcutId::ALL`]
    /// (unique element ids across the group cards); `gx` is the row's place
    /// in its own card (separator rule).
    fn render_row(
        &self,
        id: ShortcutId,
        ix: usize,
        gx: usize,
        recording: Option<ShortcutId>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        widgets::card_row(theme, gx == 0)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .flex()
                    .flex_col()
                    .child(widgets::row_title(theme, id.localized_label(cx)))
                    .when(
                        matches!(id, ShortcutId::NextSession | ShortcutId::PrevSession),
                        |row| {
                            row.child(widgets::meta_line(
                                theme,
                                vec![
                                    div()
                                        .child("Navigate within the focused pane.")
                                        .into_any_element(),
                                ],
                            ))
                        },
                    ),
            )
            .child(self.render_binding_control(id, ix, recording, theme, cx))
    }

    fn render_binding_control(
        &self,
        id: ShortcutId,
        ix: usize,
        recording: Option<ShortcutId>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let page = cx.entity().downgrade();
        let reset_page = page.clone();
        binding_control(
            id,
            ix,
            self.keymap.get(id),
            recording == Some(id),
            theme,
            move |_, cx| {
                reset_page
                    .update(cx, |this, cx| {
                        this.keymap.reset(id);
                        this.stop_recording();
                        this.commit(cx);
                    })
                    .ok();
            },
            move |window, cx| {
                page.update(cx, |this, cx| this.start_recording(id, window, cx))
                    .ok();
            },
        )
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    // Kept for the appshots half of this page (appshots.rs), whose host still
    // carries the drag-move listener itself.
    fn on_bar_drag_move(
        &mut self,
        event: &gpui::DragMoveEvent<popover::MenuScrollbarDrag>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.rail_drag_to(event.event.position.y) {
            cx.notify();
        }
    }

    /// The shared rail under the id of whichever page is showing. Kept as a
    /// method because the appshots half of this page renders through it.
    fn render_scrollbar(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let id = if self.appshots_page {
            "appshots-settings-page-scrollbar"
        } else if self.general_page {
            "general-settings-page-scrollbar"
        } else {
            "shortcuts-page-scrollbar"
        };
        popover::rail(self, id, theme, cx)
    }
}

impl popover::ScrollRailHost for ShortcutsPage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

/// One rebindable shortcut on the settings page of the feature it drives
/// (Settings → Voice). Records and refuses combos exactly like a Shortcuts
/// row, then saves straight to the store and re-applies the keymap.
pub struct ShortcutField {
    id: ShortcutId,
    focus: FocusHandle,
    recording: bool,
    recording_subscriptions: Option<[gpui::Subscription; 3]>,
    notice: Option<SharedString>,
}

impl ShortcutField {
    pub fn new(id: ShortcutId, cx: &mut Context<Self>) -> Self {
        cx.on_release(|field, _| {
            if field.recording {
                crate::appshots::set_recording(false);
            }
        })
        .detach();
        Self {
            id,
            focus: cx.focus_handle(),
            recording: false,
            recording_subscriptions: None,
            notice: None,
        }
    }

    fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = true;
        crate::appshots::set_recording(true);
        let field = cx.entity().downgrade();
        // Bound actions run before Div key listeners; intercept first so the
        // chord being recorded (⌘D itself) never starts dictation.
        let interceptor = cx.intercept_keystrokes(move |event, window, cx| {
            let _ = field.update(cx, |field, cx| {
                if field.focus.is_focused(window) {
                    field.record_keystroke(&event.keystroke, cx);
                }
            });
        });
        let blur = cx.on_blur(&self.focus, window, |field, _, cx| {
            field.stop_recording();
            cx.notify();
        });
        // The Voice page outlives its window (closing it keeps the app
        // running), and a close does not blur. Never leave Appshots'
        // capture shortcut suspended.
        let field = cx.entity().downgrade();
        let closed = cx.on_window_closed(move |cx, _| {
            field
                .update(cx, |field, cx| {
                    field.stop_recording();
                    cx.notify();
                })
                .ok();
        });
        self.recording_subscriptions = Some([interceptor, blur, closed]);
        self.notice = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn stop_recording(&mut self) {
        if self.recording {
            crate::appshots::set_recording(false);
        }
        self.recording = false;
        self.recording_subscriptions = None;
    }

    fn record_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        let mods = &keystroke.modifiers;
        match record_key(
            &keystroke.key,
            mods.control,
            mods.alt,
            mods.shift,
            mods.platform,
        ) {
            RecordOutcome::Cancelled => self.stop_recording(),
            RecordOutcome::Ignored => {}
            RecordOutcome::Set(combo) => {
                self.stop_recording();
                let current = crate::settings::current(cx);
                self.notice = refusal(
                    &current.keymap,
                    current.composer_send_behavior,
                    self.id,
                    &combo,
                );
                if self.notice.is_none() {
                    self.save(Some(combo), cx);
                }
            }
        }
        cx.notify();
        cx.stop_propagation();
    }

    /// `None` restores the default binding.
    fn save(&mut self, combo: Option<String>, cx: &mut Context<Self>) {
        let id = self.id;
        crate::settings::update(
            crate::settings::SavePolicy::Immediate,
            cx,
            |settings| match combo {
                Some(combo) => settings.keymap.set(id, combo),
                None => settings.keymap.reset(id),
            },
        );
        let current = crate::settings::current(cx);
        crate::shell::apply_keymap(cx, &current.keymap, current.composer_send_behavior);
        cx.notify();
    }
}

impl Render for ShortcutField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let combo = crate::settings::current(cx).keymap.get(self.id).to_string();
        let ix = ShortcutId::ALL
            .iter()
            .position(|&id| id == self.id)
            .unwrap_or(0);
        let reset = cx.entity().downgrade();
        let record = reset.clone();
        let helper: Option<SharedString> = if self.recording {
            Some("Press Escape to cancel.".into())
        } else {
            self.notice.clone()
        };
        div()
            .id("shortcut-field")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .items_end()
            .gap(px(4.0))
            .child(binding_control(
                self.id,
                ix,
                &combo,
                self.recording,
                &theme,
                move |_, cx| {
                    reset
                        .update(cx, |field, cx| {
                            field.stop_recording();
                            field.notice = None;
                            field.save(None, cx);
                        })
                        .ok();
                },
                move |window, cx| {
                    record
                        .update(cx, |field, cx| field.start_recording(window, cx))
                        .ok();
                },
            ))
            .children(helper.map(|helper| {
                div()
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .child(helper)
            }))
    }
}

/// Reset (when customized) plus the click-to-record combo chip; recording
/// inverts it to the accent wash. Shared by Settings → Shortcuts and the
/// feature pages that own a shortcut ([`ShortcutField`]).
fn binding_control(
    id: ShortcutId,
    ix: usize,
    combo: &str,
    is_recording: bool,
    theme: &Theme,
    on_reset: impl Fn(&mut Window, &mut gpui::App) + 'static,
    on_record: impl Fn(&mut Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let accent = theme.accent;
    let combo = combo.to_string();
    let non_default = combo != id.default_combo();
    let chip_text: SharedString = if is_recording {
        "Press keys…".into()
    } else {
        display_combo(&combo).into()
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(20.0))
        .when(non_default && !is_recording, |el| {
            el.child(
                div()
                    .id(("shortcut-reset", ix))
                    .role(gpui::Role::Button)
                    .aria_label(format!("Reset {} shortcut", id.label()))
                    .min_h(px(24.0))
                    .tab_index(0)
                    .focus_visible(move |style| style.border_2().border_color(accent))
                    .text_size(crate::typography::text_xs())
                    .text_color(theme.text_muted)
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.text))
                    .on_click(move |_, window, cx| on_reset(window, cx))
                    .child(SharedString::from("Reset")),
            )
        })
        .child(
            div()
                .id(("shortcut-combo", ix))
                .role(gpui::Role::Button)
                .aria_label(format!(
                    "Change {} shortcut: {}",
                    id.label(),
                    display_combo(&combo)
                ))
                .tab_index(0)
                .min_w(px(96.0))
                .h(px(widgets::SELECT_HEIGHT))
                .px(px(12.0))
                .rounded(px(7.0))
                // Same glass wash as the settings dropdowns; the
                // transparent edge is held for the focus ring.
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(move |style| style.border_color(accent))
                .flex()
                .items_center()
                .justify_center()
                .font_family(theme.font_mono.clone())
                .text_size(crate::typography::text_xs())
                .cursor_pointer()
                .map(|el| {
                    if is_recording {
                        el.bg(accent.opacity(0.16))
                            .border_color(accent.opacity(0.55))
                            .text_color(theme.text)
                    } else {
                        let hover_key = format!("shortcut-combo-{ix}-hover");
                        el.bg(crate::motion::hover_blend(
                            &hover_key,
                            widgets::select_fill(theme, false),
                            widgets::select_fill(theme, true),
                        ))
                        .on_hover(crate::motion::hover_listener(hover_key))
                        .text_color(theme.text)
                    }
                })
                .on_click(move |_, window, cx| on_record(window, cx))
                .child(chip_text),
        )
}

/// Why `combo` cannot be bound to `id`, if it cannot. Conflicts never
/// persist; they're refused at record time, naming the owner (zuse
/// settings.shortcuts.tsx: "… is already assigned to …"). Pure.
fn refusal(
    keymap: &KeymapConfig,
    behavior: ComposerSendBehavior,
    id: ShortcutId,
    combo: &str,
) -> Option<SharedString> {
    if id == ShortcutId::CaptureAppshot && crate::appshots::validate_shortcut(combo).is_err() {
        return Some(
            format!(
                "Use {} with a letter, number, function key or navigation key.",
                if cfg!(target_os = "macos") {
                    "Control, Option or Command"
                } else {
                    "Control or Alt"
                }
            )
            .into(),
        );
    }
    if !matches!(id, ShortcutId::Desktop(command) if command.context()==Some("MessageComposer"))
        && send_combo_is_reserved(behavior, combo)
    {
        return Some(format!("{} is reserved for the composer.", display_combo(combo)).into());
    }
    conflict_owner(keymap, id, combo).map(|owner| {
        // Name the page for shortcuts that live on their feature's page.
        let page = match group(owner) {
            page @ ("Appshots" | "Voice") => format!(" in Settings → {page}"),
            _ => String::new(),
        };
        format!(
            "{} is already assigned to {}{page}.",
            display_combo(combo),
            owner.label()
        )
        .into()
    })
}

/// The shortcut (other than `id`) already bound to `combo`, if any. Pure.
pub fn conflict_owner(keymap: &KeymapConfig, id: ShortcutId, combo: &str) -> Option<ShortcutId> {
    ShortcutId::ALL.into_iter().find(|&other| {
        other.available()
            && other != id.canonical()
            && other.overlaps_context(id)
            && crate::settings::platform_combo(keymap.get(other))
                == crate::settings::platform_combo(combo)
    })
}

pub fn send_combo_is_reserved(_behavior: ComposerSendBehavior, combo: &str) -> bool {
    combo == "mod-enter"
}

pub fn modifier_send_label(is_macos: bool) -> &'static str {
    if is_macos { "⌘ Enter" } else { "Ctrl Enter" }
}

/// The page's sections, in display order. [`group`] is a total match, so every
/// [`ShortcutId::ALL`] entry lands in exactly one — a shortcut added later
/// extends the match and appears on the page by construction
/// (`every_shortcut_lands_in_a_rendered_group` holds the other half: its group
/// name must be listed here).
const GROUP_ORDER: [&str; 11] = [
    "Application",
    "Navigation",
    "Composer",
    "Appearance",
    "Files",
    "Browser",
    "Panels",
    "Sessions",
    "Jump to session",
    "Appshots",
    "Voice",
];

/// The section a shortcut's row renders under.
fn group(id: ShortcutId) -> &'static str {
    match id {
        ShortcutId::Desktop(command) => command.group(),
        ShortcutId::RandomWallpaper => "Appearance",
        ShortcutId::CaptureAppshot => "Appshots",
        ShortcutId::SaveFile => "Files",
        ShortcutId::BrowserReload => "Browser",
        ShortcutId::ToggleSidebar
        | ShortcutId::ToggleChanges
        | ShortcutId::ToggleFiles
        | ShortcutId::ToggleTerminal => "Panels",
        ShortcutId::NewProject => "Projects",
        ShortcutId::ToggleDictation => "Voice",
        ShortcutId::OpenModelPicker
        | ShortcutId::NewSession
        | ShortcutId::NextSession
        | ShortcutId::PrevSession
        | ShortcutId::ArchiveSession => "Sessions",
        ShortcutId::JumpSession(_) => "Jump to session",
    }
}

impl Render for ShortcutsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Feature pages (Voice) rebind their shortcut through the store. Read
        // it back so a later commit here never republishes an older keymap.
        if self.recording.is_none()
            && let Some(store) = cx.try_global::<crate::settings::SettingsStore>()
        {
            self.keymap.clone_from(&store.current.keymap);
        }
        if self.appshots_page {
            if std::mem::take(&mut self.appshots_focus_pending) {
                window.focus(&self.focus, cx);
            }
            return self.render_appshots(window, cx);
        }
        let theme = Theme::of(cx).for_settings_surface();
        let recording = self.recording;
        let escape_stops_active_agent = self.escape_stops_active_agent;
        let send_behavior = self.composer_send_behavior;
        let compact_mode = crate::settings::transcript_compact_mode(cx);
        let quit_gesture = crate::settings::quit_gesture(cx);
        let customized = self.keymap != KeymapConfig::default()
            || escape_stops_active_agent
            || send_behavior != ComposerSendBehavior::default()
            || quit_gesture != crate::settings::QuitGesture::default();
        let modifier_label = modifier_send_label(cfg!(target_os = "macos"));

        let send_behaviors = [
            (ComposerSendBehavior::Enter, "Enter"),
            (ComposerSendBehavior::ModEnter, modifier_label),
        ];
        let send_behavior_control = widgets::select(
            "composer-send-behavior",
            "Send messages with",
            &theme,
            |page: &mut Self| &mut page.send_select,
        )
        .options(
            send_behaviors
                .iter()
                .map(|(_, label)| widgets::SelectOption::new(*label)),
            send_behaviors
                .iter()
                .position(|(behavior, _)| *behavior == send_behavior)
                .unwrap_or_default(),
        )
        .width(128.0)
        .font_family(theme.font_mono.clone())
        .on_select(move |page, ix, _, cx| page.set_composer_send_behavior(send_behaviors[ix].0, cx))
        .render(&self.send_select, cx);

        let send_behavior_row = widgets::card_row(&theme, true)
            .child(div().flex_1().min_w(px(160.0)).child(widgets::row_title(
                &theme,
                tr(cx, msg::native::send_messages_with),
            )))
            .child(send_behavior_control);
        let quit_gestures = [
            (crate::settings::QuitGesture::Press, "⌘Q"),
            (crate::settings::QuitGesture::DoublePress, "Press ⌘Q twice"),
            (crate::settings::QuitGesture::Hold, "Hold ⌘Q"),
        ];
        let quit_gesture_control = widgets::select(
            "quit-gesture",
            "Quit Zuse with",
            &theme,
            |page: &mut Self| &mut page.quit_select,
        )
        .options(
            quit_gestures
                .iter()
                .map(|(_, label)| widgets::SelectOption::new(*label)),
            quit_gestures
                .iter()
                .position(|(gesture, _)| *gesture == quit_gesture)
                .unwrap_or_default(),
        )
        .width(148.0)
        .on_select(move |page, ix, _, cx| page.set_quit_gesture(quit_gestures[ix].0, cx))
        .render(&self.quit_select, cx);
        let quit_gesture_row = widgets::card_row(&theme, true)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(&theme, "Quit Zuse with"))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            div()
                                .child("The Quit menu item always quits right away.")
                                .into_any_element(),
                        ],
                    )),
            )
            .child(quit_gesture_control);
        let compact_mode_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(
                        &theme,
                        tr(cx, msg::native::compact_mode),
                    ))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            div()
                                .child("Collapse thinking and tools.")
                                .into_any_element(),
                        ],
                    )),
            )
            .child(
                widgets::toggle_switch(&theme, compact_mode, "transcript-compact-mode")
                    .id("transcript-compact-mode-toggle")
                    .tab_index(0)
                    .role(gpui::Role::Switch)
                    .aria_label(tr(cx, msg::native::compact_mode))
                    .aria_toggled(if compact_mode {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::set_transcript_compact_mode(!compact_mode, cx);
                        cx.notify();
                    })),
            );
        let compact_model_picker = crate::settings::compact_model_picker(cx);
        let compact_model_picker_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(widgets::row_title(&theme, tr(cx, msg::native::compact_model_picker)))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            div()
                                .child("Adjust effort with a slider, then open the model list when needed.")
                                .into_any_element(),
                        ],
                    )),
            )
            .child(
                widgets::toggle_switch(&theme, compact_model_picker, "compact-model-picker")
                    .id("compact-model-picker-toggle")
                    .tab_index(0)
                    .role(gpui::Role::Switch)
                    .aria_label(tr(cx, msg::native::compact_model_picker))
                    .aria_toggled(if compact_model_picker {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::update(
                            crate::settings::SavePolicy::Debounced,
                            cx,
                            |settings| settings.compact_model_picker = !compact_model_picker,
                        );
                        cx.refresh_windows();
                        cx.notify();
                    })),
            );
        let escape_behavior_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(
                        &theme,
                        tr(cx, msg::native::stop_agent_with_escape),
                    ))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            div()
                                .child("When no dialog or menu is open.")
                                .into_any_element(),
                        ],
                    )),
            )
            .child(
                widgets::toggle_switch(
                    &theme,
                    escape_stops_active_agent,
                    "escape-stops-active-agent",
                )
                .id("escape-stops-active-agent-toggle")
                .debug_selector(|| "escape-stops-active-agent-toggle".into())
                .tab_index(0)
                .role(gpui::Role::Switch)
                .aria_label(tr(cx, msg::native::stop_active_agent_with_escape))
                .aria_toggled(if escape_stops_active_agent {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .focus_visible(|s| s.border_2().border_color(theme.accent))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_escape_stops_active_agent(!escape_stops_active_agent, cx);
                })),
            );
        let direct_steer = crate::settings::direct_steer_enabled(cx);
        let direct_steer_row = widgets::card_row(&theme, false)
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.0))
                    .child(widgets::row_title(
                        &theme,
                        tr(cx, msg::native::direct_steer),
                    ))
                    .child(widgets::meta_line(
                        &theme,
                        vec![
                            div()
                                .child(tr(cx, msg::native::direct_steer_description))
                                .into_any_element(),
                        ],
                    )),
            )
            .child(
                widgets::toggle_switch(&theme, direct_steer, "direct-steer")
                    .id("direct-steer-toggle")
                    .debug_selector(|| "direct-steer-toggle".into())
                    .tab_index(0)
                    .role(gpui::Role::Switch)
                    .aria_label(tr(cx, msg::native::direct_steer))
                    .aria_toggled(if direct_steer {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .focus_visible(|s| s.border_2().border_color(theme.accent))
                    .cursor_pointer()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                            settings.direct_steer_enabled = !direct_steer
                        });
                        cx.refresh_windows();
                        cx.notify();
                    })),
            );
        if self.general_page {
            let pull_request_destination = crate::settings::current(cx).pull_request_destination;
            let pull_request_destination_control = widgets::select(
                "pull-request-destination",
                "Open pull requests in",
                &theme,
                |page: &mut Self| &mut page.pull_request_destination_select,
            )
            .options(
                PullRequestDestination::ALL
                    .into_iter()
                    .map(|destination| widgets::SelectOption::new(destination.label())),
                PullRequestDestination::ALL
                    .into_iter()
                    .position(|destination| destination == pull_request_destination)
                    .unwrap_or_default(),
            )
            .width(160.0)
            .on_select(|_, ix, _, cx| {
                crate::settings::update(SavePolicy::Immediate, cx, |settings| {
                    settings.pull_request_destination = PullRequestDestination::ALL[ix];
                });
                cx.refresh_windows();
            })
            .render(&self.pull_request_destination_select, cx);
            let pull_request_destination_row = widgets::card_row(&theme, true)
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.0))
                        .child(widgets::row_title(
                            &theme,
                            tr(cx, msg::native::open_pull_requests_in),
                        ))
                        .child(widgets::meta_line(
                            &theme,
                            vec![
                                div()
                                    .child("Applies to PR badges and the Pull requests board.")
                                    .into_any_element(),
                            ],
                        )),
                )
                .child(pull_request_destination_control);
            let scrollbar = self.render_scrollbar(&theme, cx);
            return div()
                .id("general-settings-page-host")
                .relative()
                .size_full()
                .on_hover(cx.listener(Self::on_scroll_hovered))
                .child(
                    crate::edge_fade::edge_faded(
                        16.0,
                        true,
                        true,
                        div()
                            .id("general-settings-page")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll.scroll)
                            .child(
                                widgets::settings_page_column(window)
                                    .child(self.general_header(&theme, cx))
                                    .child(
                                        widgets::section_stack()
                                            .children(managed::card(
                                                self.state.read(cx).managed_policy(),
                                                &theme,
                                                cx,
                                            ))
                                            // The Zuse account card is cloud-only;
                                            // leave no empty slot in local-only builds.
                                            .when(zuse_viewport::cloud_gate::enabled(), |stack| {
                                                stack.child(self.general_account.clone())
                                            })
                                            .child(
                                                widgets::group(&theme, "Import", "").child(
                                                    widgets::section_card(&theme).mt_0().child(
                                                        widgets::card_row(&theme, true)
                                                            .child(widgets::row_copy(
                                                                &theme,
                                                                &tr(cx, msg::native::import_from_electron),
                                                                &tr(cx, msg::native::move_chats_and_settings_from_electron),
                                                            ))
                                                            .child(
                                                                widgets::text_action(&theme, widgets::ActionTone::Outlined, "Import…")
                                                                    .id("settings-desktop-import")
                                                                    .role(gpui::Role::Button)
                                                                    .tab_index(0)
                                                                    .on_click(|_, window, cx| {
                                                                        window.dispatch_action(Box::new(crate::desktop_import::OpenDesktopImport), cx)
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        widgets::card_row(&theme, false)
                                                            .child(widgets::row_copy(
                                                                &theme,
                                                                "Import from T3 Code",
                                                                "Projects and threads from every connected computer",
                                                            ))
                                                            .child(
                                                                widgets::text_action(&theme, widgets::ActionTone::Outlined, "Import…")
                                                                    .id("settings-t3-import")
                                                                    .role(gpui::Role::Button)
                                                                    .tab_index(0)
                                                                    .on_click(|_, window, cx| {
                                                                        window.dispatch_action(Box::new(crate::t3_import::OpenT3Import), cx)
                                                                    }),
                                                            ),
                                                    ),
                                                ),
                                            )
                                            .child(self.general_preferences(&theme, cx))
                                            .when(cfg!(target_os = "macos"), |el| {
                                                el.child(widgets::section_card(&theme).mt_0().child(quit_gesture_row))
                                            })
                                            .child(div().flex().flex_col().gap(px(16.))
                                                .child(
                                                widgets::group(&theme, tr(cx, msg::commands::command_group_composer), "").child(
                                                    widgets::section_card(&theme)
                                                        .mt_0()
                                                        .child(send_behavior_row)
                                                        .child(compact_mode_row)
                                                        .child(compact_model_picker_row)
                                                        .child(escape_behavior_row)
                                                        .child(direct_steer_row),
                                                ),
                                            )
                                            .child(widgets::section(
                                                &theme,
                                                "Links",
                                                widgets::section_card(&theme)
                                                    .mt_0()
                                                    .child(pull_request_destination_row),
                                            ))
                                            .child(self.thread_naming.clone())
                                            .child(self.worktrees.clone()))
                                            .child(self.general_app_updates(&theme, cx))
                                            .child(general_page::diagnostics(&theme)),
                                    ),
                            ),
                    )
                    .fade_overflow_y(&self.scroll.scroll),
                )
                .children(scrollbar)
                .into_any_element();
        }
        // One block per group, each under its small section label — the flat
        // 16-row table read as one undifferentiated wall. `ix` (the id's
        // position in ALL) keys the interactive elements, so ids stay unique
        // across blocks. The section wrapper owns the spacing, so the block's
        // own top margin is zeroed.
        let mut groups: Vec<gpui::AnyElement> = Vec::new();
        for name in GROUP_ORDER {
            // Feature pages own these: Settings → Appshots and → Voice.
            if name == "Appshots" || name == "Voice" {
                continue;
            }
            let mut card = widgets::section_card(&theme).mt_0();
            let ids = ShortcutId::ALL.into_iter().filter(|&id| group(id) == name);
            for (gx, id) in ids.enumerate() {
                let ix = ShortcutId::ALL.iter().position(|&a| a == id).unwrap_or(0);
                card = card.child(self.render_row(id, ix, gx, recording, &theme, cx));
            }
            groups.push(widgets::section(&theme, name, card).into_any_element());
        }

        // Helper line stays in the muted tone even for a rejected conflict —
        // the message names the specific clash (zuse settings.shortcuts.tsx).
        let helper: SharedString = if recording.is_some() {
            "Press Escape to cancel.".into()
        } else if let Some(notice) = self.conflict_notice.clone() {
            notice
        } else {
            "Shortcuts must be unique.".into()
        };

        let scrollbar = self.render_scrollbar(&theme, cx);
        div()
            .id("shortcuts-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("shortcuts-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .track_focus(&self.focus)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title_with_action(
                                    &theme,
                                    "Keyboard shortcuts",
                                    None,
                                    "Click a binding, then press the new key combination.",
                                    Some({
                                        // `disabled:opacity-35` when nothing is
                                        // customized or while recording.
                                        let disabled = !customized || recording.is_some();
                                        // Same face and sizing as the Pull Requests
                                        // Merge button's non-primary state.
                                        widgets::action_button(&theme, widgets::ActionTone::Filled)
                                            .id("shortcuts-restore-defaults")
                                            .role(gpui::Role::Button)
                                            .aria_label("Restore default shortcuts")
                                            .tab_index(if disabled { -1 } else { 0 })
                                            .flex_none()
                                            .min_h(px(26.0))
                                            .px(px(10.0))
                                            .py_0()
                                            .when(disabled, |el| el.opacity(0.35).cursor_default())
                                            .when(!disabled, |el| {
                                                el.on_click(cx.listener(|this, _, _, cx| {
                                                    this.keymap = KeymapConfig::default();
                                                    crate::settings::update(
                                                        SavePolicy::Debounced,
                                                        cx,
                                                        |settings| {
                                                            settings.quit_gesture =
                                                                Default::default();
                                                        },
                                                    );
                                                    this.stop_recording();
                                                    this.conflict_notice = None;
                                                    this.commit(cx);
                                                    this.set_escape_stops_active_agent(false, cx);
                                                    this.set_composer_send_behavior(
                                                        ComposerSendBehavior::Enter,
                                                        cx,
                                                    );
                                                }))
                                            })
                                            .child(
                                                crate::icons::icon(crate::icons::RESTART)
                                                    .size(px(13.0))
                                                    .text_color(theme.text_muted),
                                            )
                                            .child(SharedString::from("Restore defaults"))
                                            .into_any_element()
                                    }),
                                ))
                                .child(widgets::section_stack().children(groups))
                                .child(
                                    div()
                                        .mt(px(12.0))
                                        .px(px(4.0))
                                        .min_h(px(20.0))
                                        .flex()
                                        .justify_center()
                                        .text_size(crate::typography::text_xs())
                                        .text_color(theme.text_muted)
                                        .child(helper),
                                ),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
            .into_any_element()
    }
}
