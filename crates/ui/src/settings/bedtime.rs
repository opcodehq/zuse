//! Settings → Bedtime: set up, change or turn off the nightly lock
//! ([`crate::bedtime`]).
//!
//! Setup asks for a passcode that someone else types. After that, changing
//! the schedule, changing the passcode or turning the lock off all ask for it
//! first, so the person being kept to bedtime cannot quietly undo it.

use chrono::{Duration, Local};
use gpui::{Context, Entity, SharedString, Window, div, prelude::*, px};
use zuse_viewport::input::{Changed, Submitted, TextInput};

use crate::bedtime::{self, BedtimeConfig, NIGHT_LABELS, PASSCODE_MIN_LEN, TimeOfDay};
use crate::popover;
use crate::settings::widgets::{self, ActionTone};
use crate::theme::Theme;

/// Minutes each press of a time stepper moves.
const STEP_MINUTES: i32 = 15;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protected {
    Change,
    TurnOff,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Not set up, or a summary of the active schedule.
    Overview,
    /// First-time setup: schedule plus a new passcode.
    Setup,
    /// Waiting for the passcode before a protected action.
    Verify(Protected),
    /// Changing an active schedule after the passcode was entered.
    Edit,
}

#[derive(Clone, Copy)]
enum Which {
    Lock,
    Unlock,
}

pub struct BedtimePage {
    scroll: widgets::PageScroll,
    mode: Mode,
    lock_at: TimeOfDay,
    unlock_at: TimeOfDay,
    nights: [bool; 7],
    /// In Edit, whether a new passcode replaces the current one.
    change_passcode: bool,
    passcode: Option<Entity<TextInput>>,
    confirm: Option<Entity<TextInput>>,
    verify: Option<Entity<TextInput>>,
    error: Option<String>,
    /// Focus the passcode field on the next render, once it exists.
    focus_verify: bool,
}

impl BedtimePage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let config = bedtime::config(cx);
        Self {
            scroll: widgets::PageScroll::default(),
            mode: Mode::Overview,
            lock_at: config.lock_at,
            unlock_at: config.unlock_at,
            nights: config.nights,
            change_passcode: false,
            passcode: None,
            confirm: None,
            verify: None,
            error: None,
            focus_verify: false,
        }
    }

    fn input(
        slot: &mut Option<Entity<TextInput>>,
        placeholder: &str,
        submit: fn(&mut Self, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        slot.get_or_insert_with(|| {
            let input = cx.new(|cx| TextInput::password(placeholder, window, cx));
            cx.subscribe(&input, move |this, _, _: &Submitted, cx| submit(this, cx))
                .detach();
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                if this.error.take().is_some() {
                    cx.notify();
                }
            })
            .detach();
            input
        })
        .clone()
    }

    fn clear_inputs(&mut self, cx: &mut Context<Self>) {
        for input in [&self.passcode, &self.confirm, &self.verify]
            .into_iter()
            .flatten()
        {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        let config = bedtime::config(cx);
        if matches!(mode, Mode::Setup | Mode::Edit)
            && !matches!(self.mode, Mode::Setup | Mode::Edit)
        {
            self.lock_at = config.lock_at;
            self.unlock_at = config.unlock_at;
            self.nights = config.nights;
        }
        self.mode = mode;
        self.change_passcode = false;
        self.error = None;
        self.clear_inputs(cx);
        self.focus_verify = matches!(mode, Mode::Verify(_));
        cx.notify();
    }

    fn value(slot: &Option<Entity<TextInput>>, cx: &Context<Self>) -> String {
        slot.as_ref()
            .map(|input| input.read(cx).value(cx))
            .unwrap_or_default()
    }

    fn step(&mut self, which: Which, delta: i32, cx: &mut Context<Self>) {
        let time = match which {
            Which::Lock => &mut self.lock_at,
            Which::Unlock => &mut self.unlock_at,
        };
        // Snap off-grid times to the step before moving.
        let snapped = i32::from(time.minutes()) / STEP_MINUTES * STEP_MINUTES;
        let base = TimeOfDay::new(0, 0).shifted(snapped);
        *time = if snapped == i32::from(time.minutes()) {
            base.shifted(delta)
        } else if delta > 0 {
            base.shifted(STEP_MINUTES)
        } else {
            base
        };
        self.error = None;
        cx.notify();
    }

    fn toggle_night(&mut self, index: usize, cx: &mut Context<Self>) {
        self.nights[index] = !self.nights[index];
        self.error = None;
        cx.notify();
    }

    fn draft_problem(&self) -> Option<&'static str> {
        if self.lock_at == self.unlock_at {
            return Some("Pick an opening time that's different from the lock time.");
        }
        if !self.nights.iter().any(|night| *night) {
            return Some("Pick at least one night.");
        }
        None
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(problem) = self.draft_problem() {
            self.error = Some(problem.to_owned());
            cx.notify();
            return;
        }
        let needs_passcode = self.mode == Mode::Setup || self.change_passcode;
        let passcode = Self::value(&self.passcode, cx);
        if needs_passcode {
            if passcode.chars().count() < PASSCODE_MIN_LEN {
                self.error = Some(format!(
                    "Use a passcode with at least {PASSCODE_MIN_LEN} characters."
                ));
                cx.notify();
                return;
            }
            if passcode != Self::value(&self.confirm, cx) {
                self.error = Some("The two passcodes don't match.".to_owned());
                cx.notify();
                return;
            }
        }
        let result = bedtime::save_schedule(
            self.lock_at,
            self.unlock_at,
            self.nights,
            needs_passcode.then_some(passcode.as_str()),
            cx,
        );
        match result {
            Ok(()) => {
                crate::toast::success(
                    cx,
                    format!(
                        "Bedtime lock is on. Zuse locks at {} and opens at {}.",
                        self.lock_at.label(),
                        self.unlock_at.label()
                    ),
                );
                self.set_mode(Mode::Overview, cx);
            }
            Err(err) => {
                self.error = Some(format!("Couldn't save the bedtime lock: {err}"));
                cx.notify();
            }
        }
    }

    fn verify(&mut self, cx: &mut Context<Self>) {
        let Mode::Verify(action) = self.mode else {
            return;
        };
        let code = Self::value(&self.verify, cx);
        if code.is_empty() {
            return;
        }
        match bedtime::verify(&code, cx) {
            Ok(()) => match action {
                Protected::Change => self.set_mode(Mode::Edit, cx),
                Protected::TurnOff => match bedtime::turn_off(cx) {
                    Ok(()) => {
                        crate::toast::info(cx, "Bedtime lock is off.");
                        self.set_mode(Mode::Overview, cx);
                    }
                    Err(err) => {
                        self.error = Some(format!("Couldn't turn the lock off: {err}"));
                        cx.notify();
                    }
                },
            },
            Err(err) => {
                if let Some(input) = &self.verify {
                    input.update(cx, |input, cx| input.set_value(String::new(), cx));
                }
                self.error = Some(err.message(chrono::Utc::now()));
                cx.notify();
            }
        }
    }

    fn on_scroll_hovered(&mut self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if self.scroll.set_list_hovered(*hovered) {
            cx.notify();
        }
    }

    // ---- pieces ----

    fn nights_summary(nights: &[bool; 7]) -> String {
        match nights {
            [true, true, true, true, true, true, true] => "Every night".to_owned(),
            // Sunday through Thursday: the nights before a school or work day.
            [true, true, true, true, false, false, true] => "School nights (Sun–Thu)".to_owned(),
            [true, true, true, true, true, false, false] => "Weeknights (Mon–Fri)".to_owned(),
            [false, false, false, false, true, true, false] => "Weekends (Fri–Sat)".to_owned(),
            _ => NIGHT_LABELS
                .iter()
                .zip(nights)
                .filter(|(_, on)| **on)
                .map(|(label, _)| *label)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    fn duration_label(lock_at: TimeOfDay, unlock_at: TimeOfDay) -> String {
        let minutes =
            (i32::from(unlock_at.minutes()) - i32::from(lock_at.minutes())).rem_euclid(24 * 60);
        bedtime::countdown(Duration::minutes(i64::from(minutes)))
    }

    fn stepper(
        &self,
        theme: &Theme,
        which: Which,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (time, key) = match which {
            Which::Lock => (self.lock_at, "lock"),
            Which::Unlock => (self.unlock_at, "unlock"),
        };
        let arrow = |id: String, icon: &'static str, label: &'static str, delta: i32| {
            div()
                .id(SharedString::from(id))
                .role(gpui::Role::Button)
                .aria_label(label)
                .size(px(26.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(theme.glass_hover()))
                .on_click(cx.listener(move |this, _, _, cx| this.step(which, delta, cx)))
                .child(
                    crate::icons::icon(icon)
                        .size(px(12.))
                        .text_color(theme.text_muted),
                )
        };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(theme.input_glass_bg())
            .border_1()
            .border_color(theme.border)
            .child(arrow(
                format!("bedtime-{key}-earlier"),
                crate::icons::ALT_ARROW_LEFT,
                "15 minutes earlier",
                -STEP_MINUTES,
            ))
            .child(
                div()
                    .w(px(78.))
                    .flex()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(13.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_strong)
                    .child(SharedString::from(time.label())),
            )
            .child(arrow(
                format!("bedtime-{key}-later"),
                crate::icons::ALT_ARROW_RIGHT,
                "15 minutes later",
                STEP_MINUTES,
            ))
    }

    fn night_chips(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex_none()
            .flex()
            .gap(px(4.))
            .children(NIGHT_LABELS.iter().enumerate().map(|(index, label)| {
                let on = self.nights[index];
                div()
                    .id(SharedString::from(format!("bedtime-night-{index}")))
                    .role(gpui::Role::CheckBox)
                    .aria_label(*label)
                    .aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .w(px(38.))
                    .py(px(5.))
                    .rounded(px(7.))
                    .flex()
                    .justify_center()
                    .text_size(crate::typography::ui_rems(11.))
                    .cursor_pointer()
                    .border_1()
                    .when(on, |el| {
                        el.bg(theme.accent.opacity(0.16))
                            .border_color(theme.accent.opacity(0.45))
                            .text_color(theme.text_strong)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!on, |el| {
                        el.border_color(theme.border)
                            .text_color(theme.text_muted)
                            .hover(|s| s.bg(theme.glass_hover()))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_night(index, cx)))
                    .child(*label)
            }))
    }

    fn field(theme: &Theme, label: &str, input: Entity<TextInput>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .flex_1()
            .min_w(px(180.))
            .child(
                div()
                    .text_size(crate::typography::ui_rems(11.))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(label.to_owned())),
            )
            .child(input_box(theme, input))
    }

    fn hero(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let point = |icon: &'static str, title: &str, copy: &str| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .size(px(26.))
                        .rounded(px(7.))
                        .bg(theme.wash(0.06))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::icon(icon)
                                .size(px(13.))
                                .text_color(theme.text_muted),
                        ),
                )
                .child(widgets::row_copy(theme, title, copy))
        };
        widgets::section_card(theme)
            .mt_0()
            .child(
                div()
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(18.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .child(night_badge(52.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(
                                        div()
                                            .text_size(crate::typography::ui_rems(15.))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.text_strong)
                                            .child("Put Zuse to bed on time"),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::typography::ui_rems(12.))
                                            .line_height(crate::typography::ui_rems(17.))
                                            .text_color(theme.text_muted)
                                            .child("Pick a bedtime. Zuse locks itself then, and opens again on its own in the morning."),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .child(point(
                                crate::icons::MOON,
                                "Locks at bedtime",
                                "The whole window is covered by a lock screen until morning, even if you restart the app.",
                            ))
                            .child(point(
                                crate::icons::KEY_MINIMALISTIC,
                                "A passcode someone else keeps",
                                "Ask a parent or friend to type it. It's needed to unlock early, change the times or turn the lock off.",
                            ))
                            .child(point(
                                crate::icons::CHECK_CIRCLE,
                                "Nothing gets lost",
                                "Running agents keep working and your chats are right where you left them.",
                            )),
                    )
                    .child(
                        div().flex().child(
                            widgets::text_action(theme, ActionTone::Solid, "Set up bedtime lock")
                                .id("bedtime-setup")
                                .on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Setup, cx))),
                        ),
                    ),
            )
    }

    fn status(
        &self,
        theme: &Theme,
        config: &BedtimeConfig,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let local = Local::now().naive_local();
        let (headline, meta) = if let Some(window) = config.window_at(local) {
            // Inside tonight's lock but open: a passcode unlock is running.
            let now = chrono::Utc::now();
            let until = config.unlocked_until.unwrap_or(now);
            if until >= bedtime::local_to_utc(window.end) {
                (
                    "Unlocked for the rest of tonight".to_owned(),
                    format!(
                        "Unlocked with the passcode · Locks again {} at {}",
                        bedtime::day_phrase(
                            config
                                .next_window_after(local)
                                .map_or(window.end, |next| next.start),
                            local,
                        ),
                        config.lock_at.label()
                    ),
                )
            } else {
                (
                    format!(
                        "Unlocked for {} more",
                        bedtime::countdown(until - now + Duration::seconds(59))
                    ),
                    "Unlocked early with the passcode · Then it locks again until morning"
                        .to_owned(),
                )
            }
        } else if let Some(next) = config.next_window_after(local) {
            (
                format!(
                    "Locks {} at {}",
                    bedtime::day_phrase(next.start, local),
                    config.lock_at.label()
                ),
                format!(
                    "In {} · Opens again at {}",
                    bedtime::countdown(next.start - local + Duration::seconds(59)),
                    config.unlock_at.label()
                ),
            )
        } else {
            ("Bedtime lock is on".to_owned(), String::new())
        };
        widgets::section_card(theme).mt_0().child(
            div()
                .p(px(18.))
                .flex()
                .items_center()
                .gap(px(14.))
                .child(night_badge(44.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(crate::typography::ui_rems(15.))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme.text_strong)
                                .child(SharedString::from(headline)),
                        )
                        .when(!meta.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(crate::typography::ui_rems(12.))
                                    .text_color(theme.text_muted)
                                    .child(SharedString::from(meta)),
                            )
                        }),
                )
                .child(widgets::badge_active(theme, "On"))
                .child(
                    widgets::text_action(theme, ActionTone::Outlined, "Preview")
                        .id("bedtime-preview")
                        .on_click(cx.listener(|_, _, _, cx| bedtime::set_preview(true, cx))),
                ),
        )
    }

    fn schedule_summary(&self, theme: &Theme, config: &BedtimeConfig) -> impl IntoElement + use<> {
        let row = |first: bool, title: &str, copy: &str, value: String| {
            widgets::card_row(theme, first)
                .child(widgets::row_copy(theme, title, copy))
                .child(
                    div()
                        .flex_none()
                        .text_size(crate::typography::ui_rems(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text)
                        .child(SharedString::from(value)),
                )
        };
        widgets::section_card(theme)
            .mt_0()
            .child(row(
                true,
                "Locks at",
                "The lock screen covers Zuse.",
                config.lock_at.label(),
            ))
            .child(row(
                false,
                "Opens at",
                "Zuse unlocks on its own.",
                config.unlock_at.label(),
            ))
            .child(row(
                false,
                "Nights",
                "The nights Zuse goes to bed.",
                Self::nights_summary(&config.nights),
            ))
            .child(row(
                false,
                "Passcode",
                "Needed to unlock early or change anything here.",
                "Set".to_owned(),
            ))
    }

    fn schedule_editor(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lock_stepper = self.stepper(theme, Which::Lock, cx);
        let unlock_stepper = self.stepper(theme, Which::Unlock, cx);
        let chips = self.night_chips(theme, cx);
        widgets::section_card(theme)
            .mt_0()
            .child(
                widgets::card_row(theme, true)
                    .child(widgets::row_copy(
                        theme,
                        "Lock at",
                        "When the lock screen covers Zuse.",
                    ))
                    .child(lock_stepper),
            )
            .child(
                widgets::card_row(theme, false)
                    .child(widgets::row_copy(
                        theme,
                        "Opens at",
                        "Zuse unlocks on its own.",
                    ))
                    .child(unlock_stepper),
            )
            .child(
                widgets::card_row(theme, false)
                    .child(widgets::row_copy(
                        theme,
                        "Nights",
                        "The nights Zuse goes to bed.",
                    ))
                    .child(chips),
            )
            .child(
                widgets::card_row(theme, false).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_size(crate::typography::ui_rems(12.))
                        .text_color(theme.text_muted)
                        .child(
                            crate::icons::icon(crate::icons::MOON)
                                .size(px(13.))
                                .text_color(theme.text_muted),
                        )
                        .child(SharedString::from(format!(
                            "{} · Locked for {} each night",
                            Self::nights_summary(&self.nights),
                            Self::duration_label(self.lock_at, self.unlock_at)
                        ))),
                ),
            )
    }

    fn passcode_editor(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let passcode = Self::input(&mut self.passcode, "New passcode", Self::save, window, cx);
        let confirm = Self::input(&mut self.confirm, "Type it again", Self::save, window, cx);
        let editing = self.mode == Mode::Edit;
        let show_fields = !editing || self.change_passcode;
        let mut card = widgets::section_card(theme).mt_0();
        if editing {
            let on = self.change_passcode;
            card = card.child(
                widgets::card_row(theme, true)
                    .child(widgets::row_copy(
                        theme,
                        "Change passcode",
                        "Otherwise the current passcode stays.",
                    ))
                    .child(
                        div()
                            .id("bedtime-change-passcode")
                            .role(gpui::Role::Switch)
                            .aria_label("Change passcode")
                            .aria_toggled(if on {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.change_passcode = !this.change_passcode;
                                this.error = None;
                                cx.notify();
                            }))
                            .child(widgets::toggle_switch(theme, on, "bedtime-change-passcode")),
                    ),
            );
        }
        if show_fields {
            card = card.child(
                widgets::card_row(theme, !editing).child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .p(px(10.))
                                .rounded(px(8.))
                                .bg(theme.wash(0.04))
                                .child(
                                    crate::icons::icon(crate::icons::KEY_MINIMALISTIC)
                                        .size(px(14.))
                                        .mt(px(1.))
                                        .text_color(theme.text_muted),
                                )
                                .child(
                                    div()
                                        .text_size(crate::typography::ui_rems(12.))
                                        .line_height(crate::typography::ui_rems(17.))
                                        .text_color(theme.text_muted)
                                        .child("Hand the keyboard to a parent or a friend and let them type this. Don't look! You only need it to unlock early or change the lock."),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(12.))
                                .child(Self::field(theme, "Passcode", passcode))
                                .child(Self::field(theme, "Confirm passcode", confirm)),
                        ),
                ),
            );
        }
        card
    }

    fn actions(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let primary = if self.mode == Mode::Setup {
            "Turn on bedtime lock"
        } else {
            "Save changes"
        };
        div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .child(
                widgets::text_action(theme, ActionTone::Quiet, "Cancel")
                    .id("bedtime-cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Overview, cx))),
            )
            .child(
                widgets::text_action(theme, ActionTone::Solid, primary)
                    .id("bedtime-save")
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
    }

    fn verify_card(
        &mut self,
        theme: &Theme,
        action: Protected,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let input = Self::input(
            &mut self.verify,
            "Bedtime passcode",
            Self::verify,
            window,
            cx,
        );
        if std::mem::take(&mut self.focus_verify) {
            input.update(cx, |input, cx| input.focus(cx));
        }
        let (title, copy, button, tone) = match action {
            Protected::Change => (
                "Enter the passcode to make changes",
                "Ask whoever set the bedtime lock to type it.",
                "Continue",
                ActionTone::Solid,
            ),
            Protected::TurnOff => (
                "Enter the passcode to turn the lock off",
                "Turning it off also forgets the passcode.",
                "Turn off",
                ActionTone::Danger,
            ),
        };
        widgets::section_card(theme).mt_0().child(
            div()
                .p(px(18.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex_none()
                                .size(px(34.))
                                .rounded(px(9.))
                                .bg(theme.wash(0.06))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    crate::icons::icon(crate::icons::ACCESS_ASK)
                                        .size(px(15.))
                                        .text_color(theme.text),
                                ),
                        )
                        .child(widgets::row_copy(theme, title, copy)),
                )
                .child(input_box(theme, input).max_w(px(320.)))
                .when_some(self.error.clone(), |el, error| {
                    el.child(widgets::inline_error(theme, error))
                })
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            widgets::text_action(theme, tone, button)
                                .id("bedtime-verify")
                                .on_click(cx.listener(|this, _, _, cx| this.verify(cx))),
                        )
                        .child(
                            widgets::text_action(theme, ActionTone::Quiet, "Cancel")
                                .id("bedtime-verify-cancel")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.set_mode(Mode::Overview, cx)),
                                ),
                        ),
                ),
        )
    }
}

/// A passcode field's frame, matching the settings select controls.
fn input_box(theme: &Theme, input: Entity<TextInput>) -> gpui::Div {
    div()
        .w_full()
        .px(px(6.))
        .py(px(3.))
        .rounded(px(7.))
        .bg(theme.input_glass_bg())
        .border_1()
        .border_color(theme.border_strong)
        .child(input)
}

/// The moon on a small night-sky tile, shared by the page's cards.
fn night_badge(size: f32) -> gpui::Div {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(gpui::linear_gradient(
            160.0,
            gpui::linear_color_stop(gpui::rgb(0x2a2a2a), 0.0),
            gpui::linear_color_stop(gpui::rgb(0x0c0c0c), 1.0),
        ))
        .border_1()
        .border_color(gpui::white().opacity(0.08))
        .flex()
        .items_center()
        .justify_center()
        .child(
            crate::icons::icon(crate::icons::MOON)
                .size(px(size * 0.42))
                .text_color(gpui::rgb(0xf4e3b5)),
        )
}

impl popover::ScrollRailHost for BedtimePage {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        self.scroll.rail_bar()
    }

    fn rail_scroll(&self) -> Option<gpui::ScrollHandle> {
        self.scroll.rail_scroll()
    }
}

impl Render for BedtimePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).for_settings_surface();
        let config = bedtime::config(cx);
        // The schedule went away underneath an edit (another window turned
        // it off): fall back to the overview.
        if matches!(self.mode, Mode::Edit | Mode::Verify(_)) && !config.armed() {
            self.mode = Mode::Overview;
        }
        let stack = widgets::section_stack();
        let stack = match self.mode {
            Mode::Overview if !config.armed() => stack.child(self.hero(&theme, cx)),
            Mode::Overview => {
                let status = self.status(&theme, &config, cx);
                stack
                    .child(status)
                    .child(widgets::section(
                        &theme,
                        "Schedule",
                        self.schedule_summary(&theme, &config),
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                widgets::text_action(&theme, ActionTone::Filled, "Change schedule")
                                    .id("bedtime-change")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_mode(Mode::Verify(Protected::Change), cx)
                                    })),
                            )
                            .child(
                                widgets::text_action(&theme, ActionTone::Quiet, "Turn off…")
                                    .id("bedtime-turn-off")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_mode(Mode::Verify(Protected::TurnOff), cx)
                                    })),
                            ),
                    )
            }
            Mode::Verify(action) => stack.child(self.verify_card(&theme, action, window, cx)),
            Mode::Setup | Mode::Edit => {
                let schedule = self.schedule_editor(&theme, cx);
                let passcode = self.passcode_editor(&theme, window, cx);
                let actions = self.actions(&theme, cx);
                stack
                    .child(widgets::section(&theme, "Schedule", schedule))
                    .child(widgets::section(&theme, "Passcode", passcode))
                    .when_some(self.error.clone(), |el, error| {
                        el.child(widgets::inline_error(&theme, error))
                    })
                    .child(actions)
            }
        };

        let scrollbar = popover::rail(self, "bedtime-page-scrollbar", &theme, cx);
        div()
            .id("bedtime-page-host")
            .relative()
            .size_full()
            .on_hover(cx.listener(Self::on_scroll_hovered))
            .child(
                crate::edge_fade::edge_faded(
                    16.0,
                    true,
                    true,
                    div()
                        .id("bedtime-page")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll.scroll)
                        .child(
                            widgets::settings_page_column(window)
                                .child(widgets::section_title(
                                    &theme,
                                    "Bedtime",
                                    "Lock Zuse at night so you get to sleep. It opens again on its own in the morning.",
                                ))
                                .child(stack),
                        ),
                )
                .fade_overflow_y(&self.scroll.scroll),
            )
            .children(scrollbar)
    }
}
