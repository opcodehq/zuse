//! The full-window bedtime lock screen. The shell renders it in place of the
//! whole app while [`super::locked`] reports a lock, so nothing behind it can
//! be clicked, typed into or reached with a shortcut.
//!
//! It always uses its own night palette, whatever the app theme: it is meant
//! to be seen late at night and to read as "the day is over", not as a dialog.
//! The screen is still and quiet: a moon, the time and one sentence, with
//! the night's progress and the unlock control kept small at the bottom. No
//! continuous animation runs while it is up, only a short fade when the
//! unlock sheet opens and a shake on a wrong passcode.

use std::time::Duration as StdDuration;

use chrono::{Duration, Local, NaiveDateTime, Timelike, Utc};
use gpui::{
    Animation, AnimationExt as _, Context, Entity, FocusHandle, Focusable, Hsla, KeyDownEvent,
    SharedString, Task, Window, div, prelude::*, px, relative, rgb, rgba,
};
use zuse_viewport::input::{Changed, Submitted, TextInput};

use super::{Locked, PasscodeError, TimeOfDay, UnlockFor};

/// Shell-visible events.
pub enum LockScreenEvent {
    /// The preview's "Exit preview" was pressed.
    ExitPreview,
}

impl gpui::EventEmitter<LockScreenEvent> for LockScreen {}

pub struct LockScreen {
    focus: FocusHandle,
    locked: Locked,
    /// Chats with an agent still running behind the lock.
    working: usize,
    /// The unlock sheet is open.
    unlocking: bool,
    /// Bumped each time the sheet opens, to replay its entrance.
    opened: u32,
    /// Bumped on each wrong passcode, to replay the shake.
    shakes: u32,
    span: UnlockFor,
    passcode: Option<Entity<TextInput>>,
    error: Option<PasscodeError>,
    /// Redraws once a second while a wrong-guess pause counts down.
    ticker: Option<Task<()>>,
}

// Night palette.
// Neutral blacks and greys; the warm moon is the only colour.
const SKY: u32 = 0x0c0c0d;
const SKY_BOTTOM: u32 = 0x050505;
const SHEET: u32 = 0x171717;
const MOON: u32 = 0xf6e7bd;
const TEXT: u32 = 0xf2f2f0;
const MUTED: u32 = 0x9c9c98;
const FAINT: u32 = 0x62625f;
const ERROR: u32 = 0xf6a5a5;
const AWAKE: u32 = 0x8fd6a8;

/// Fixed star field: (x, y, size, alpha). Deterministic so the sky does not
/// shimmer between frames; denser and brighter towards the top.
const STARS: [(f32, f32, f32, f32); 46] = [
    (0.04, 0.06, 2.0, 0.7),
    (0.09, 0.15, 1.0, 0.45),
    (0.13, 0.04, 1.5, 0.55),
    (0.17, 0.24, 2.0, 0.35),
    (0.21, 0.10, 1.0, 0.6),
    (0.26, 0.19, 1.5, 0.4),
    (0.30, 0.05, 2.5, 0.65),
    (0.34, 0.28, 1.0, 0.3),
    (0.39, 0.13, 1.5, 0.5),
    (0.44, 0.03, 1.0, 0.55),
    (0.48, 0.21, 2.0, 0.3),
    (0.53, 0.09, 1.0, 0.6),
    (0.57, 0.17, 1.5, 0.4),
    (0.61, 0.04, 2.0, 0.5),
    (0.66, 0.26, 1.0, 0.35),
    (0.70, 0.11, 2.5, 0.6),
    (0.74, 0.20, 1.0, 0.45),
    (0.79, 0.06, 1.5, 0.55),
    (0.83, 0.16, 2.0, 0.4),
    (0.87, 0.03, 1.0, 0.6),
    (0.91, 0.23, 1.5, 0.35),
    (0.95, 0.10, 2.0, 0.55),
    (0.98, 0.30, 1.0, 0.4),
    (0.02, 0.33, 1.5, 0.35),
    (0.07, 0.45, 1.0, 0.3),
    (0.12, 0.56, 1.5, 0.25),
    (0.06, 0.68, 1.0, 0.25),
    (0.15, 0.80, 2.0, 0.2),
    (0.10, 0.91, 1.0, 0.2),
    (0.22, 0.38, 1.0, 0.3),
    (0.24, 0.62, 1.0, 0.2),
    (0.20, 0.95, 1.5, 0.15),
    (0.93, 0.40, 1.0, 0.35),
    (0.88, 0.52, 1.5, 0.25),
    (0.96, 0.63, 1.0, 0.3),
    (0.84, 0.74, 1.0, 0.2),
    (0.91, 0.86, 2.0, 0.18),
    (0.78, 0.93, 1.0, 0.2),
    (0.76, 0.42, 1.0, 0.25),
    (0.80, 0.60, 1.5, 0.2),
    (0.31, 0.88, 1.0, 0.15),
    (0.67, 0.86, 1.0, 0.15),
    (0.42, 0.40, 1.0, 0.2),
    (0.58, 0.36, 1.0, 0.22),
    (0.36, 0.50, 1.0, 0.15),
    (0.63, 0.55, 1.0, 0.15),
];

/// The crescent and its glow as one vector image: a radial gradient keeps the
/// glow smooth where layered translucent circles would band.
const MOON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="240" viewBox="0 0 240 240">
<defs><radialGradient id="glow" cx="50%" cy="50%" r="50%">
<stop offset="0" stop-color="#f6e7bd" stop-opacity="0.26"/>
<stop offset="0.35" stop-color="#f6e7bd" stop-opacity="0.09"/>
<stop offset="1" stop-color="#f6e7bd" stop-opacity="0"/>
</radialGradient></defs>
<circle cx="120" cy="120" r="120" fill="url(#glow)"/>
<path transform="translate(84 84) scale(3)" d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" fill="#f6e7bd"/>
</svg>"##;

fn moon_image() -> &'static std::sync::Arc<gpui::Image> {
    static IMAGE: std::sync::OnceLock<std::sync::Arc<gpui::Image>> = std::sync::OnceLock::new();
    IMAGE.get_or_init(|| {
        std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Svg,
            MOON_SVG.as_bytes().to_vec(),
        ))
    })
}

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn white(alpha: f32) -> Hsla {
    gpui::white().opacity(alpha)
}

fn time_label(at: NaiveDateTime) -> String {
    TimeOfDay::new(at.hour() as u16, at.minute() as u16).label()
}

/// When an unlock of this length would end, never past the morning.
fn span_end(span: UnlockFor, now: NaiveDateTime, opens_at: NaiveDateTime) -> NaiveDateTime {
    match span {
        UnlockFor::Minutes15 => (now + Duration::minutes(15)).min(opens_at),
        UnlockFor::Hour => (now + Duration::hours(1)).min(opens_at),
        UnlockFor::Tonight => opens_at,
    }
}

impl LockScreen {
    pub fn new(locked: Locked, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            locked,
            working: 0,
            unlocking: false,
            opened: 0,
            shakes: 0,
            span: UnlockFor::Minutes15,
            passcode: None,
            error: None,
            ticker: None,
        }
    }

    pub fn set_locked(
        &mut self,
        locked: Locked,
        working: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.locked != locked || self.working != working {
            self.locked = locked;
            self.working = working;
            cx.notify();
        }
        // Keep keyboard focus inside the lock screen so no shortcut reaches
        // the app hidden behind it.
        let inside = self.focus.contains_focused(window, cx)
            || self
                .passcode
                .as_ref()
                .is_some_and(|input| input.focus_handle(cx).is_focused(window));
        if !inside {
            window.focus(&self.focus, cx);
        }
    }

    fn paused_until(&self) -> Option<chrono::DateTime<Utc>> {
        match self.error {
            Some(PasscodeError::Paused { until }) if until > Utc::now() => Some(until),
            _ => None,
        }
    }

    fn open_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.unlocking {
            return;
        }
        self.unlocking = true;
        self.opened = self.opened.wrapping_add(1);
        if self.paused_until().is_none() {
            self.error = None;
        }
        let input = self.passcode.get_or_insert_with(|| {
            let input = cx.new(|cx| {
                TextInput::password("Passcode", window, cx)
                    .with_single_line_metrics(15., 20.)
                    .with_fixed_colors(color(TEXT), color(FAINT), cx)
            });
            cx.subscribe(&input, |this, _, _: &Submitted, cx| this.submit(cx))
                .detach();
            // Re-render so the Unlock button wakes up once something is typed.
            cx.subscribe(&input, |this, _, _: &Changed, cx| {
                if matches!(this.error, Some(PasscodeError::Wrong { .. })) {
                    this.error = None;
                }
                cx.notify();
            })
            .detach();
            input
        });
        input.update(cx, |input, cx| input.focus(cx));
        cx.notify();
    }

    fn close_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.unlocking = false;
        if self.paused_until().is_none() {
            self.error = None;
        }
        if let Some(input) = &self.passcode {
            input.update(cx, |input, cx| input.set_value(String::new(), cx));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn typed(&self, cx: &Context<Self>) -> String {
        self.passcode
            .as_ref()
            .map(|input| input.read(cx).value(cx))
            .unwrap_or_default()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.passcode.clone() else {
            return;
        };
        let code = self.typed(cx);
        if code.is_empty() || self.paused_until().is_some() {
            return;
        }
        input.update(cx, |input, cx| input.set_value(String::new(), cx));
        match super::unlock(&code, self.span, cx) {
            Ok(_) => {
                self.unlocking = false;
                self.error = None;
                let message = match self.span {
                    UnlockFor::Tonight => "Unlocked for the rest of tonight.".to_owned(),
                    span => format!(
                        "Unlocked until {}. Zuse locks again after that.",
                        time_label(span_end(
                            span,
                            Local::now().naive_local(),
                            self.locked.opens_at
                        ))
                    ),
                };
                crate::toast::success(cx, message);
            }
            Err(err) => {
                self.error = Some(err);
                self.shakes = self.shakes.wrapping_add(1);
                self.arm_ticker(cx);
            }
        }
        cx.notify();
    }

    fn arm_ticker(&mut self, cx: &mut Context<Self>) {
        if self.paused_until().is_none() {
            self.ticker = None;
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(StdDuration::from_secs(1))
                    .await;
                let still_paused = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        if this.paused_until().is_some() {
                            return true;
                        }
                        this.error = None;
                        false
                    })
                    .unwrap_or(false);
                if !still_paused {
                    break;
                }
            }
        }));
    }

    // ---- pieces ----

    fn render_sky(&self) -> gpui::Div {
        div()
            .absolute()
            .inset_0()
            .bg(color(SKY))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(relative(0.6))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(rgba(0x0c0c0d00), 0.0),
                        gpui::linear_color_stop(color(SKY_BOTTOM), 1.0),
                    )),
            )
            .children(STARS.iter().map(|&(x, y, size, alpha)| {
                div()
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .size(px(size))
                    .rounded_full()
                    .bg(white(alpha * 0.8))
            }))
    }

    /// A crescent moon inside a soft radial glow.
    fn render_moon(&self, size: f32) -> gpui::Img {
        gpui::img(moon_image().clone()).size(px(size)).flex_none()
    }

    /// A thin line from lock time to morning with a dot for now.
    fn render_night_line(&self, now: NaiveDateTime) -> gpui::Div {
        let Locked {
            starts_at,
            opens_at,
            ..
        } = self.locked;
        let total = (opens_at - starts_at).num_seconds().max(1) as f32;
        let done = ((now - starts_at).num_seconds() as f32 / total).clamp(0., 1.);
        let label = |text: String| {
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(color(FAINT))
                .child(SharedString::from(text))
        };
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(label(time_label(starts_at)))
            .child(
                div()
                    .relative()
                    .w(px(220.))
                    .h(px(2.))
                    .rounded_full()
                    .bg(white(0.08))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(done))
                            .rounded_full()
                            .bg(rgba(0xf6e7bd73)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(-2.))
                            .left(relative(done))
                            .ml(px(-3.))
                            .size(px(6.))
                            .rounded_full()
                            .bg(color(MOON)),
                    ),
            )
            .child(label(time_label(opens_at)))
    }

    fn render_footer(&self, now: NaiveDateTime, cx: &mut Context<Self>) -> gpui::Div {
        let status = match self.working {
            0 => None,
            1 => Some("1 agent still working".to_owned()),
            count => Some(format!("{count} agents still working")),
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(36.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(16.))
            .child(self.render_night_line(now))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(12.))
                    .text_color(color(FAINT))
                    .when_some(status, |el, status| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(5.)).rounded_full().bg(color(AWAKE)))
                                .child(SharedString::from(status)),
                        )
                        .child(div().text_color(white(0.15)).child("·"))
                    })
                    .child(
                        div()
                            .id("bedtime-unlock-open")
                            .role(gpui::Role::Button)
                            .aria_label("Unlock with passcode")
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.text_color(color(MUTED)))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_unlock(window, cx)),
                            )
                            .child("Unlock with passcode"),
                    ),
            )
    }

    fn render_unlock_sheet(&self, now: NaiveDateTime, cx: &mut Context<Self>) -> gpui::AnyElement {
        let utc = Utc::now();
        let paused = self.paused_until();
        let can_submit = paused.is_none() && !self.typed(cx).is_empty();
        let reduced = crate::motion::reduced_motion(cx);
        let error = self.error.filter(|err| match err {
            PasscodeError::Paused { until } => *until > utc,
            _ => true,
        });
        let span = self.span;
        let opens_at = self.locked.opens_at;

        let field = div()
            .w_full()
            .h(px(42.))
            .flex()
            .items_center()
            .px(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(if error.is_some() {
                rgba(0xf6a5a580).into()
            } else {
                white(0.1)
            })
            .bg(rgba(0x00000059))
            .when(paused.is_some(), |el| el.opacity(0.5))
            .child(div().flex_1().min_w_0().children(self.passcode.clone()));

        let segments = div()
            .id("bedtime-unlock-for")
            .role(gpui::Role::RadioGroup)
            .aria_label("Unlock for")
            .w_full()
            .flex()
            .p(px(3.))
            .rounded(px(10.))
            .bg(white(0.05))
            .children(UnlockFor::ALL.into_iter().map(|choice| {
                let selected = choice == span;
                let label = match choice {
                    UnlockFor::Minutes15 => "15 min",
                    UnlockFor::Hour => "1 hour",
                    UnlockFor::Tonight => "Tonight",
                };
                div()
                    .id(SharedString::from(format!("bedtime-unlock-for-{choice:?}")))
                    .role(gpui::Role::RadioButton)
                    .aria_label(choice.label())
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .flex_1()
                    .h(px(30.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .cursor_pointer()
                    .when(selected, |el| {
                        el.bg(white(0.12))
                            .text_color(color(TEXT))
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .when(!selected, |el| {
                        el.text_color(color(MUTED))
                            .hover(|s| s.text_color(color(TEXT)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.span = choice;
                        cx.notify();
                    }))
                    .child(label)
            }));
        let span_note = match span {
            UnlockFor::Tonight => format!("Stays open until {}.", time_label(opens_at)),
            span => format!(
                "Locks again at {}.",
                time_label(span_end(span, now, opens_at))
            ),
        };

        let button_label: SharedString = match paused {
            Some(until) => format!(
                "Try again in {}",
                super::countdown((until - utc).max(Duration::seconds(1)))
            )
            .into(),
            None => "Unlock".into(),
        };
        let unlock_button = div()
            .id("bedtime-unlock-submit")
            .role(gpui::Role::Button)
            .aria_label("Unlock")
            .w_full()
            .h(px(42.))
            .rounded(px(10.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .when(!can_submit, |el| {
                el.bg(white(0.06)).text_color(color(FAINT))
            })
            .when(can_submit, |el| {
                el.bg(color(MOON))
                    .text_color(color(0x1a1814))
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.92))
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            })
            .child(button_label);

        let sheet = div()
            .id("bedtime-unlock-panel")
            .role(gpui::Role::Dialog)
            .aria_label("Unlock early")
            .occlude()
            .relative()
            .w(px(340.))
            .max_w_full()
            .px(px(24.))
            .pt(px(24.))
            .pb(px(16.))
            .rounded(px(20.))
            .bg(color(SHEET))
            .border_1()
            .border_color(white(0.07))
            .shadow_2xl()
            .flex()
            .flex_col()
            .items_center()
            // The lock screen's moon, small, so the panel belongs to the night.
            .child(self.render_moon(88.).mt(px(-30.)).mb(px(-16.)))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(color(TEXT))
                    .child("Enter passcode"),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(12.))
                    .text_color(color(MUTED))
                    .text_center()
                    .child("Ask whoever set your bedtime to type it."),
            )
            .child(div().mt(px(20.)).w_full().child(field))
            .when_some(error, |el, error| {
                el.child(
                    div()
                        .id("bedtime-unlock-error")
                        .role(gpui::Role::Alert)
                        .mt(px(8.))
                        .w_full()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .text_color(color(ERROR))
                        .child(match error {
                            // The button carries the countdown.
                            PasscodeError::Paused { .. } => {
                                "Too many wrong tries. Unlocking is paused for a bit.".to_owned()
                            }
                            error => error.message(utc),
                        }),
                )
            })
            .child(div().mt(px(16.)).w_full().child(segments))
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(11.))
                    .text_color(color(FAINT))
                    .child(SharedString::from(span_note)),
            )
            .child(div().mt(px(20.)).w_full().child(unlock_button))
            .child(
                div()
                    .id("bedtime-unlock-cancel")
                    .role(gpui::Role::Button)
                    .mt(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .text_size(px(12.))
                    .text_color(color(MUTED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(color(TEXT)))
                    .on_click(cx.listener(|this, _, window, cx| this.close_unlock(window, cx)))
                    .child("Cancel"),
            );
        let sheet = if reduced || self.shakes == 0 {
            sheet.into_any_element()
        } else {
            sheet
                .with_animation(
                    SharedString::from(format!("bedtime-shake-{}", self.shakes)),
                    Animation::new(StdDuration::from_millis(380)),
                    |el, t| {
                        let wobble = (t * std::f32::consts::PI * 6.).sin() * (1. - t) * 9.;
                        el.left(px(wobble))
                    },
                )
                .into_any_element()
        };
        let layer = div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("bedtime-unlock-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000cc))
                    .on_click(cx.listener(|this, _, window, cx| this.close_unlock(window, cx))),
            )
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(20.))
                    .child(sheet),
            );
        if reduced {
            layer.into_any_element()
        } else {
            layer
                .with_animation(
                    SharedString::from(format!("bedtime-sheet-in-{}", self.opened)),
                    Animation::new(StdDuration::from_millis(160)),
                    |el, t| {
                        let t = 1. - (1. - t).powi(3);
                        el.opacity(t).top(px((1. - t) * 8.))
                    },
                )
                .into_any_element()
        }
    }

    fn render_preview_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        div()
            .absolute()
            .top(px(44.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .pl(px(12.))
                    .pr(px(4.))
                    .py(px(4.))
                    .rounded_full()
                    .bg(white(0.06))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(color(MUTED))
                            .child("Preview"),
                    )
                    .child(
                        div()
                            .id("bedtime-exit-preview")
                            .role(gpui::Role::Button)
                            .px(px(10.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(white(0.1))
                            .text_size(px(12.))
                            .text_color(color(TEXT))
                            .cursor_pointer()
                            .hover(|s| s.bg(white(0.16)))
                            .on_click(
                                cx.listener(|_, _, _, cx| cx.emit(LockScreenEvent::ExitPreview)),
                            )
                            .child("Exit preview"),
                    ),
            )
    }
}

impl Focusable for LockScreen {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for LockScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now_local = Local::now();
        let now = now_local.naive_local();
        let compact = window.viewport_size().height < px(640.);
        let clock = now_local.format("%-I:%M").to_string();
        let meridiem = now_local.format("%p").to_string();
        let date = now_local.format("%A, %B %-d").to_string();

        let center = div()
            .flex()
            .flex_col()
            .items_center()
            .child(self.render_moon(if compact { 120. } else { 168. }))
            .child(
                div()
                    .mt(px(if compact { -24. } else { -36. }))
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(if compact { 76. } else { 104. }))
                            .line_height(px(if compact { 80. } else { 108. }))
                            .font_weight(gpui::FontWeight::EXTRA_LIGHT)
                            .text_color(color(TEXT))
                            .child(SharedString::from(clock)),
                    )
                    .child(
                        div()
                            .mt(px(if compact { 14. } else { 20. }))
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(color(MUTED))
                            .child(SharedString::from(meridiem)),
                    ),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(14.))
                    .text_color(color(MUTED))
                    .child(SharedString::from(date)),
            )
            .child(
                div()
                    .mt(px(if compact { 20. } else { 32. }))
                    .text_size(px(17.))
                    .text_color(white(0.88))
                    .text_center()
                    .child(SharedString::from(format!(
                        "Zuse is asleep until {}.",
                        time_label(self.locked.opens_at)
                    ))),
            );

        div()
            .id("bedtime-lock-screen")
            .track_focus(&self.focus)
            .key_context("BedtimeLock")
            .role(gpui::Role::Dialog)
            .aria_label("Bedtime lock")
            .absolute()
            .inset_0()
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.unlocking {
                    this.close_unlock(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(self.render_sky())
            .child(
                div()
                    .absolute()
                    .inset_0()
                    // Sit a little above true center so the footer has room.
                    .pb(px(if compact { 70. } else { 90. }))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px(px(24.))
                    .child(center),
            )
            .child(self.render_footer(now, cx))
            .when(self.locked.preview, |el| {
                el.child(self.render_preview_bar(cx))
            })
            .when(self.unlocking, |el| {
                el.child(self.render_unlock_sheet(now, cx))
            })
    }
}
