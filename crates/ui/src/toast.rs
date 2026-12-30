//! Sonner-style toasts: transient feedback stacked in the window's
//! top-right corner, just under the titlebar.
//!
//! The behaviour follows sonner's defaults:
//! - Toasts last four seconds. The countdown pauses while the pointer is over
//!   the stack and while the window is inactive.
//! - Collapsed, the newest toast sits in front and up to two older ones peek
//!   below it, each a step narrower (sonner's 5% scale).
//! - Hovering the stack fans the toasts out into a list.
//! - New toasts drop in from above; dismissed ones fade away.
//! - A toast is dismissed by swiping it off to the right.
//!
//! Push from anywhere with [`error`], [`success`] or [`info`]; the shell
//! mounts [`render_toaster`] once per window.
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Global, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, point, px,
};

use gpui::prelude::FluentBuilder;

use crate::motion::CubicBezier;
use crate::theme::Theme;
use crate::tooltip::TooltipExt as _;
use zuse_viewport::privacy::SensitiveText;

const DURATION: Duration = Duration::from_millis(4000);
const VISIBLE: usize = 3;
/// Sonner's `--gap` and `--width`, and its desktop viewport offset.
const GAP: f32 = 14.0;
const WIDTH: f32 = 356.0;
const OFFSET: f32 = 24.0;
/// Default corner: below the titlebar and in from the right edge, matching
/// the agent-updates card that toasts stack under.
const TOP_GAP: f32 = 12.0;
const RIGHT_GAP: f32 = 16.0;
/// A plain notice is a compact pill like the agent-updates card.
const PILL_RADIUS: f32 = 14.0;
const PILL_PAD_X: f32 = 12.0;
const ICON_SIZE: f32 = 16.0;
const DISMISS_SIZE: f32 = 22.0;
const ROW_GAP: f32 = 10.0;
/// Each toast behind the front one is narrower by this fraction of the width
/// (sonner scales by 5%; gpui has no element scale, so the sides inset).
const STEP_SCALE: f32 = 0.05;
const MOVE: Duration = Duration::from_millis(400);
const EXIT: Duration = Duration::from_millis(200);
const SWIPE_THRESHOLD: f32 = 45.0;
/// Sonner's `cubic-bezier(.215, .61, .355, 1)`.
const EASE: CubicBezier = CubicBezier::new(0.215, 0.61, 0.355, 1.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Error,
    Success,
    Info,
}

/// A value easing from one target to the next, restarting from wherever it
/// is whenever the target moves.
#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    started: Instant,
}

impl Glide {
    fn new(value: f32, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            started: now,
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / MOVE.as_secs_f32();
        EASE.eval(t.clamp(0.0, 1.0))
    }

    fn value(&self, now: Instant) -> f32 {
        crate::motion::lerp(self.from, self.to, self.progress(now))
    }

    fn retarget(&mut self, target: f32, now: Instant, snap: bool) {
        if snap {
            *self = Self::new(target, now);
        } else if (self.to - target).abs() > 0.01 {
            self.from = self.value(now);
            self.to = target;
            self.started = now;
        }
    }

    fn moving(&self, now: Instant) -> bool {
        self.progress(now) < 1.0
    }
}

#[derive(Clone)]
struct ToastAction {
    key: SharedString,
    label: SharedString,
    title: Option<&'static str>,
    run: Rc<dyn Fn(&mut Window, &mut App)>,
}

struct Toast {
    id: u64,
    kind: ToastKind,
    message: SharedString,
    action: Option<ToastAction>,
    created: Instant,
    /// Countdown left, and when it last resumed (`None` while paused).
    remaining: Duration,
    resumed: Option<Instant>,
    closing: Option<Instant>,
    /// Natural height, measured each paint.
    height: f32,
    bottom: Option<Glide>,
    clip: Option<Glide>,
    swipe: f32,
    swipe_from: Option<f32>,
}

impl Toast {
    fn expired(&self, now: Instant) -> bool {
        self.resumed
            .is_some_and(|since| now.saturating_duration_since(since) >= self.remaining)
    }

    fn pause(&mut self, now: Instant) {
        if let Some(since) = self.resumed.take() {
            self.remaining = self
                .remaining
                .saturating_sub(now.saturating_duration_since(since));
        }
    }

    fn resume(&mut self, now: Instant) {
        if self.resumed.is_none() {
            self.resumed = Some(now);
        }
    }

    fn deadline(&self) -> Option<Instant> {
        match (self.closing, self.resumed) {
            (Some(at), _) => Some(at + EXIT),
            (None, Some(since)) => Some(since + self.remaining),
            (None, None) => None,
        }
    }
}

#[derive(Default)]
struct ToastStore {
    toasts: Vec<Toast>,
    next_id: u64,
    hovered: bool,
    expand: Option<Glide>,
    /// The single wake-up for the next expiry, replaced as deadlines move.
    wake: Option<(Instant, Task<()>)>,
}

impl Global for ToastStore {}

fn push(cx: &mut App, kind: ToastKind, message: SharedString) {
    push_with_action(cx, kind, message, None, None);
}

fn push_with_action(
    cx: &mut App,
    kind: ToastKind,
    message: SharedString,
    action: Option<ToastAction>,
    duration: Option<Duration>,
) {
    let message: SharedString = message.trim().to_owned().into();
    if message.is_empty() {
        return;
    }
    let now = Instant::now();
    let duration = duration.unwrap_or_else(|| {
        if action.is_some() {
            Duration::from_secs(12)
        } else {
            DURATION
        }
    });
    let store = cx.default_global::<ToastStore>();
    // A repeat of the live front toast restarts it instead of stacking.
    if let Some(front) = store
        .toasts
        .iter_mut()
        .rev()
        .find(|toast| toast.closing.is_none())
        && front.kind == kind
        && front.message == message
        && front.action.as_ref().map(|action| &action.key)
            == action.as_ref().map(|action| &action.key)
        && front.action.as_ref().and_then(|action| action.title)
            == action.as_ref().and_then(|action| action.title)
    {
        front.action = action;
        front.remaining = duration;
        front.resumed = (!store.hovered).then_some(now);
    } else {
        store.next_id += 1;
        let id = store.next_id;
        let hovered = store.hovered;
        store.toasts.push(Toast {
            id,
            kind,
            message,
            action,
            created: now,
            remaining: duration,
            resumed: (!hovered).then_some(now),
            closing: None,
            height: 0.0,
            bottom: None,
            clip: None,
            swipe: 0.0,
            swipe_from: None,
        });
    }
    cx.refresh_windows();
}

/// A toast of `kind`.
pub fn show(cx: &mut App, kind: ToastKind, message: impl Into<SharedString>) {
    push(cx, kind, message.into());
}

/// A failure toast.
pub fn error(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Error, message.into());
}

/// An error with an optional heading and a recovery or diagnostic action below
/// its message. Destructive actions must open a confirmation.
/// The key must identify the action target. Matching titles, messages and keys are merged.
pub fn error_with_action(
    cx: &mut App,
    title: Option<&'static str>,
    message: impl Into<SharedString>,
    key: impl Into<SharedString>,
    label: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    push_with_action(
        cx,
        ToastKind::Error,
        message.into(),
        Some(ToastAction {
            key: key.into(),
            label: label.into(),
            title,
            run: Rc::new(run),
        }),
        None,
    );
}

/// Offer five seconds of Undo for a sidebar action.
pub fn undo_with_action(
    cx: &mut App,
    message: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    push_with_action(
        cx,
        ToastKind::Info,
        message.into(),
        Some(ToastAction {
            key: "sidebar-undo".into(),
            label: "Undo".into(),
            title: None,
            run: Rc::new(run),
        }),
        Some(Duration::from_secs(5)),
    );
}

/// Close live toasts whose action key is `key`, for when the failure they
/// report has since resolved itself (a retried update that succeeded).
pub fn dismiss_by_key(cx: &mut App, key: &str) {
    let Some(store) = cx.try_global::<ToastStore>() else {
        return;
    };
    let ids: Vec<u64> = store
        .toasts
        .iter()
        .filter(|toast| {
            toast.closing.is_none()
                && toast
                    .action
                    .as_ref()
                    .is_some_and(|action| action.key.as_ref() == key)
        })
        .map(|toast| toast.id)
        .collect();
    for id in ids {
        dismiss(id, cx);
    }
}

/// A confirmation toast ("Link copied").
pub fn success(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Success, message.into());
}

/// A confirmation with somewhere to go next ("View"). Matching messages and
/// keys are merged.
pub fn success_with_action(
    cx: &mut App,
    message: impl Into<SharedString>,
    key: impl Into<SharedString>,
    label: impl Into<SharedString>,
    run: impl Fn(&mut Window, &mut App) + 'static,
) {
    push_with_action(
        cx,
        ToastKind::Success,
        message.into(),
        Some(ToastAction {
            key: key.into(),
            label: label.into(),
            title: None,
            run: Rc::new(run),
        }),
        None,
    );
}

/// A neutral notice.
pub fn info(cx: &mut App, message: impl Into<SharedString>) {
    push(cx, ToastKind::Info, message.into());
}

/// Surface a view's pending error as a toast, once: takes it out of `slot`.
/// For views that record a failure in an `Option` field and used to draw it
/// inline; call from render with the field.
pub fn take_error<M: Into<SharedString>>(slot: &mut Option<M>, cx: &mut App) {
    if let Some(message) = slot.take() {
        let message: SharedString = message.into();
        // Toasting mutates a global and refreshes windows: never mid-render.
        cx.defer(move |cx| error(cx, message));
    }
}

/// The live toasts' messages, oldest first.
#[cfg(test)]
pub fn messages(cx: &App) -> Vec<SharedString> {
    cx.try_global::<ToastStore>()
        .map(|store| {
            store
                .toasts
                .iter()
                .filter(|toast| toast.closing.is_none())
                .map(|toast| toast.message.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn dismiss(id: u64, cx: &mut App) {
    let now = Instant::now();
    if let Some(toast) = cx
        .default_global::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id && toast.closing.is_none())
    {
        toast.closing = Some(now);
    }
    cx.refresh_windows();
}

fn set_hovered(hovered: bool, cx: &mut App) {
    let now = Instant::now();
    let store = cx.default_global::<ToastStore>();
    if store.hovered == hovered {
        return;
    }
    store.hovered = hovered;
    for toast in &mut store.toasts {
        if hovered {
            toast.pause(now);
        } else {
            toast.resume(now);
        }
    }
    cx.refresh_windows();
}

/// Advance the stack: expire, remove finished exits, and pause while the
/// window is inactive. Returns whether anything is still animating.
fn tick(store: &mut ToastStore, active: bool, now: Instant) -> bool {
    let paused = store.hovered || !active;
    for toast in &mut store.toasts {
        if paused {
            toast.pause(now);
        } else {
            toast.resume(now);
        }
        if toast.closing.is_none() && toast.expired(now) {
            toast.closing = Some(now);
        }
    }
    store.toasts.retain(|toast| {
        toast
            .closing
            .is_none_or(|at| now.saturating_duration_since(at) < EXIT)
    });
    if store.toasts.is_empty() {
        store.hovered = false;
        store.expand = None;
    }
    store.toasts.iter().any(|toast| {
        toast.closing.is_some()
            || now.saturating_duration_since(toast.created) < MOVE
            || toast.bottom.is_some_and(|glide| glide.moving(now))
            || toast.clip.is_some_and(|glide| glide.moving(now))
    }) || store.expand.is_some_and(|glide| glide.moving(now))
}

/// Wake the window at the next expiry; animation frames cover the rest.
fn schedule_wake(window: &Window, cx: &mut App) {
    let store = cx.global::<ToastStore>();
    let next = store.toasts.iter().filter_map(Toast::deadline).min();
    let scheduled = store.wake.as_ref().map(|(due, _)| *due);
    let wake = match next {
        None => None,
        Some(at) if scheduled == Some(at) => return,
        Some(at) => {
            let handle = window.window_handle();
            let delay = at.saturating_duration_since(Instant::now());
            let task = cx.spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                let _ = handle.update(cx, |_, window, _| window.refresh());
            });
            Some((at, task))
        }
    };
    cx.global_mut::<ToastStore>().wake = wake;
}

fn kind_icon(kind: ToastKind, theme: &Theme) -> AnyElement {
    if kind == ToastKind::Success {
        return div()
            .size(px(16.0))
            .flex_none()
            .rounded_full()
            .bg(theme.success)
            .flex()
            .items_center()
            .justify_center()
            .child(
                crate::icons::icon(crate::icons::CHECK)
                    .size(px(11.0))
                    .text_color(gpui::white()),
            )
            .into_any_element();
    }
    let (path, color) = match kind {
        ToastKind::Error => (crate::icons::DANGER_TRIANGLE, theme.danger),
        ToastKind::Success => unreachable!(),
        ToastKind::Info => (crate::icons::INFO_CIRCLE, theme.text_muted),
    };
    crate::icons::icon(path)
        .size(px(16.0))
        .flex_none()
        .text_color(color)
        .into_any_element()
}

/// The toaster for this window, or `None` when nothing is showing.
pub fn render_toaster(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    render_toaster_at(window, cx, None)
}

/// [`render_toaster`] with the stack's top-right corner at `anchor`
/// (top, right inset) in window pixels, e.g. beneath a card already there.
pub fn render_toaster_at(
    window: &mut Window,
    cx: &mut App,
    anchor: Option<(f32, f32)>,
) -> Option<AnyElement> {
    let (anchor_top, anchor_right) =
        anchor.unwrap_or((Theme::TITLEBAR_HEIGHT + TOP_GAP, RIGHT_GAP));
    let viewport = window.viewport_size();
    let width = WIDTH
        .min(f32::from(viewport.width) - anchor_right - OFFSET)
        .max(0.0);
    let now = Instant::now();
    let reduced = cx.reduce_motion();
    let active = window.is_window_active();
    let theme = Theme::of(cx).for_popup();
    let animating = {
        let store = cx.try_global::<ToastStore>()?;
        if store.toasts.is_empty() {
            return None;
        }
        let store = cx.global_mut::<ToastStore>();
        tick(store, active, now)
    };
    let store = cx.global_mut::<ToastStore>();
    if store.toasts.is_empty() {
        store.wake = None;
        return None;
    }

    let expanded = store.hovered;
    let expand = {
        let glide = store
            .expand
            .get_or_insert_with(|| Glide::new(if expanded { 1.0 } else { 0.0 }, now));
        glide.retarget(if expanded { 1.0 } else { 0.0 }, now, reduced);
        glide.value(now)
    };

    // Newest first: index 0 is the front toast.
    let order: Vec<usize> = (0..store.toasts.len()).rev().collect();
    let live: Vec<usize> = order
        .iter()
        .copied()
        .filter(|&ix| store.toasts[ix].closing.is_none())
        .collect();
    let front_height = live
        .first()
        .map(|&ix| store.toasts[ix].height)
        .filter(|height| *height > 0.0)
        .unwrap_or(52.0);

    // Targets: where each toast rests collapsed and fanned out.
    let mut targets: HashMap<u64, (f32, f32, usize)> = HashMap::new();
    let mut stacked = 0.0;
    for (index, &ix) in live.iter().enumerate() {
        let toast = &store.toasts[ix];
        let height = if toast.height > 0.0 {
            toast.height
        } else {
            front_height
        };
        let collapsed = index as f32 * GAP;
        let fanned = stacked;
        stacked += height + GAP;
        let bottom = crate::motion::lerp(collapsed, fanned, expand);
        let clip = crate::motion::lerp(front_height, height, expand);
        targets.insert(toast.id, (bottom, clip, index));
    }
    let stack_height = live
        .iter()
        .map(|&ix| {
            let (bottom, clip, _) = targets[&store.toasts[ix].id];
            bottom + clip
        })
        .fold(0.0_f32, f32::max)
        .max(front_height);

    // Every toast in the stack shares the widest one's width, so stacked
    // notices line up on both edges instead of peeking out at odd widths.
    let stack_fit = live
        .iter()
        .map(|&ix| {
            let toast = &store.toasts[ix];
            if toast.action.is_some() {
                width
            } else {
                (2.0 * PILL_PAD_X
                    + ICON_SIZE
                    + 2.0 * ROW_GAP
                    + DISMISS_SIZE
                    + 2.0
                    + text_width(&toast.message, window, &theme))
                .min(width)
            }
        })
        .fold(0.0_f32, f32::max);

    let mut moving = animating;
    let mut children: Vec<AnyElement> = Vec::new();
    // Paint oldest first so the front toast lands on top.
    for &ix in order.iter().rev() {
        let toast = &mut store.toasts[ix];
        let id = toast.id;
        let (target_bottom, target_clip, index) = targets.get(&id).copied().unwrap_or((
            toast.bottom.map_or(0.0, |glide| glide.to),
            toast.clip.map_or(front_height, |glide| glide.to),
            usize::MAX,
        ));
        let first = toast.bottom.is_none();
        let bottom = toast
            .bottom
            .get_or_insert_with(|| Glide::new(target_bottom, now));
        bottom.retarget(target_bottom, now, reduced || first);
        let clip = toast
            .clip
            .get_or_insert_with(|| Glide::new(target_clip, now));
        clip.retarget(target_clip, now, reduced || first);
        let mut y = bottom.value(now);
        let clip_height = clip.value(now);
        moving |= bottom.moving(now) || clip.moving(now);

        // Enter: drop in from above the stack and fade in.
        let enter = if reduced {
            1.0
        } else {
            EASE.eval(
                (now.saturating_duration_since(toast.created).as_secs_f32() / MOVE.as_secs_f32())
                    .clamp(0.0, 1.0),
            )
        };
        y -= (1.0 - enter) * (clip_height + OFFSET);
        let mut opacity = enter;
        // Exit: fade out, the front toast lifting as it goes.
        if let Some(at) = toast.closing {
            let t = (now.saturating_duration_since(at).as_secs_f32() / EXIT.as_secs_f32())
                .clamp(0.0, 1.0);
            opacity *= 1.0 - t;
            if toast.swipe.abs() < 0.5 && index == usize::MAX {
                y -= t * GAP;
            }
        }
        // Past the visible count, toasts wait unseen behind the stack.
        let depth = if index == usize::MAX { 0 } else { index };
        let hidden = depth >= VISIBLE;
        if hidden {
            opacity *= expand;
        }
        let inset = WIDTH * STEP_SCALE * 0.5 * depth.min(VISIBLE) as f32 * (1.0 - expand);
        let swipe = toast.swipe;
        if swipe > 0.0 {
            opacity *= (1.0 - swipe / (WIDTH * 0.6)).clamp(0.0, 1.0);
        }
        if opacity <= 0.001 && toast.closing.is_none() && !hidden {
            // Still rising in on its first frame: nothing to hit or see yet,
            // but keep measuring below.
        } else if opacity <= 0.001 {
            continue;
        }
        let kind = toast.kind;
        let message = toast.message.clone();
        let action = toast.action.clone();
        let compact = kind == ToastKind::Error && action.is_some();
        let title = action.as_ref().and_then(|action| action.title);
        // A notice with no heading or action is a pill sized to its text,
        // right-aligned in the stack like the agent-updates card.
        let pill = action.is_none();
        // A closing toast keeps the stack's width rather than snapping.
        let fit = if stack_fit > 0.0 { stack_fit } else { width };
        // A plain notice's action (Undo) sits on its row; an error's goes
        // under the message it recovers from.
        let mut action_button = action.map(|action| {
            div()
                .id(("toast-action", id as usize))
                .debug_selector(move || format!("toast-action-{id}").into())
                .flex_none()
                .h(px(26.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .rounded(px(7.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .bg(crate::theme::wash(0.07))
                .hover(|style| style.bg(crate::theme::wash(0.13)))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(action.label.clone())
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    dismiss(id, cx);
                    (action.run)(window, cx);
                })
                .child(action.label.clone())
                .into_any_element()
        });
        let content = div()
            .id(("toast-content", id as usize))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(ROW_GAP))
            .px(px(14.0))
            .py(px(13.0))
            // Errors usually wrap: give the two lines more room.
            .when(kind == ToastKind::Error, |view| view.py(px(15.0)))
            .when(compact, |view| view.items_start().py(px(12.0)))
            .text_size(crate::typography::text_sm())
            .when(pill, |view| {
                view.px(px(PILL_PAD_X))
                    .py(px(9.0))
                    .text_size(crate::typography::text_xs())
                    .font_weight(gpui::FontWeight::MEDIUM)
            })
            .text_color(theme.text)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(compact, |view| view.h(px(20.0)))
                    .child(kind_icon(kind, &theme)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .when_some(title, |view, title| {
                        view.child(
                            div()
                                .truncate()
                                .line_height(px(20.0))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text_strong)
                                .child(SensitiveText::new(title)),
                        )
                    })
                    .child(
                        div()
                            .id(("toast-message", id as usize))
                            .debug_selector(move || format!("toast-message-{id}").into())
                            .line_height(px(21.0))
                            // Narrower cards behind the front one clip
                            // their text to one line instead of wrapping.
                            .when(pill, |view| {
                                view.line_height(px(18.0)).whitespace_nowrap().truncate()
                            })
                            .when(compact, |view| {
                                view.line_clamp(2)
                                    .text_ellipsis()
                                    .tip_above(message.clone())
                            })
                            .when(title.is_some(), |view| {
                                view.text_size(crate::typography::text_xs())
                                    .line_height(px(17.0))
                                    .text_color(theme.text_muted)
                            })
                            .child(SensitiveText::new(message.clone())),
                    )
                    .when(compact, |view| {
                        view.children(
                            action_button
                                .take()
                                .map(|button| div().mt(px(10.0)).flex().child(button)),
                        )
                    }),
            )
            .children(action_button)
            .child(
                div()
                    .id(("toast-dismiss", id as usize))
                    .debug_selector(move || format!("toast-dismiss-{id}").into())
                    .size(px(22.0))
                    .when(compact, |view| view.size(px(20.0)))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label("Dismiss notification")
                    .hover(|style| style.bg(crate::theme::wash(0.10)))
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        dismiss(id, cx);
                    })
                    .child(
                        crate::icons::icon(crate::icons::CLOSE)
                            .size(px(13.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .child(
                // Measure the natural height for the stack's layout.
                gpui::canvas(
                    move |bounds, _, cx| {
                        let height = f32::from(bounds.size.height);
                        if let Some(store) = cx.try_global::<ToastStore>()
                            && store
                                .toasts
                                .iter()
                                .find(|toast| toast.id == id)
                                .is_some_and(|toast| (toast.height - height).abs() > 0.5)
                        {
                            if let Some(toast) = cx
                                .global_mut::<ToastStore>()
                                .toasts
                                .iter_mut()
                                .find(|toast| toast.id == id)
                            {
                                toast.height = height;
                            }
                            cx.refresh_windows();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let card = div()
            .size_full()
            .rounded(px(if pill {
                PILL_RADIUS
            } else {
                crate::popover::CARD_RADIUS
            }))
            .border_1()
            .border_color(theme.border.opacity(0.7))
            .bg(crate::popover::surface_bg(&theme))
            .when(!theme.is_frost(), |el| el.shadow_lg())
            .overflow_hidden()
            .child(content);
        let toast_el = div()
            .id(("toast", id as usize))
            .role(match kind {
                ToastKind::Error => gpui::Role::Alert,
                _ => gpui::Role::Status,
            })
            .aria_label(title.map_or_else(|| message.clone(), SharedString::from))
            .when(title.is_some(), |view| view.aria_description(message))
            .absolute()
            .w(px((fit - 2.0 * inset).max(0.0)))
            .right(px(inset - swipe.max(0.0)))
            .top(px(y))
            .h(px(clip_height.max(0.0)))
            .opacity(opacity)
            // Swipe right to dismiss, as sonner does for the top-right
            // position; short swipes spring back.
            .on_mouse_down(gpui::MouseButton::Left, move |event, _, cx| {
                if let Some(toast) = cx
                    .global_mut::<ToastStore>()
                    .toasts
                    .iter_mut()
                    .find(|toast| toast.id == id)
                {
                    toast.swipe_from = Some(f32::from(event.position.x));
                }
            })
            .on_mouse_move(move |event, window, cx| {
                let Some(toast) = cx
                    .global_mut::<ToastStore>()
                    .toasts
                    .iter_mut()
                    .find(|toast| toast.id == id)
                else {
                    return;
                };
                let Some(from) = toast.swipe_from else { return };
                if !event.dragging() {
                    toast.swipe_from = None;
                    toast.swipe = 0.0;
                } else {
                    toast.swipe = (f32::from(event.position.x) - from).max(0.0);
                }
                window.refresh();
            })
            .on_mouse_up(gpui::MouseButton::Left, move |_, window, cx| {
                release_swipe(id, cx);
                window.refresh();
            })
            .on_mouse_up_out(gpui::MouseButton::Left, move |_, window, cx| {
                release_swipe(id, cx);
                window.refresh();
            })
            .child(crate::frost::frosted(
                crate::popover::CARD_RADIUS,
                crate::frost::MENU_BLUR,
                card,
            ));
        children.push(toast_el.into_any_element());
    }

    if moving {
        window.request_animation_frame();
    }
    schedule_wake(window, cx);

    // The stack spans only its (shared) card width, so the space left of
    // short pills neither blocks clicks nor holds the countdowns on hover.
    let stack_width = if stack_fit > 0.0 { stack_fit } else { width };
    let left = f32::from(viewport.width) - anchor_right - stack_width;
    // Room under the anchor. A stack taller than this scrolls in place:
    // anchored() would otherwise flip it above the anchor, over the
    // agent-updates card.
    let room = (f32::from(viewport.height) - anchor_top - OFFSET).max(0.0);
    let stack = div()
        .id("toaster")
        .debug_selector(|| "toaster".into())
        .relative()
        .w(px(stack_width))
        .h(px(stack_height))
        // The stack, not each toast, blocks what's beneath: an occluding
        // toast would stop the hit test before the stack and its hover —
        // the hover that holds every countdown.
        .occlude()
        .on_hover(|hovered, _, cx| set_hovered(*hovered, cx))
        .children(children);
    // Always the same parent, so `toaster` keeps its hover state when the
    // stack starts or stops overflowing; only the height and scroll change.
    let overflows = stack_height > room;
    let stack = div()
        .id("toaster-scroll")
        .w(px(stack_width))
        .h(px(stack_height.min(room)))
        .when(overflows, |el| el.overflow_y_scroll())
        .child(stack);
    Some(
        gpui::deferred(
            gpui::anchored()
                // Top right, under the titlebar (and any card already in that
                // corner): clear of the composer and the reading column.
                .position(point(px(left), px(anchor_top)))
                .child(stack),
        )
        .with_priority(4)
        .into_any_element(),
    )
}

/// Rendered width of a pill notice's message: its widest line, since
/// `shape_line` panics on text that contains a newline.
fn text_width(text: &str, window: &Window, theme: &Theme) -> f32 {
    text.lines()
        .map(|line| line_width(line, window, theme))
        .fold(0.0, f32::max)
}

fn line_width(text: &str, window: &Window, theme: &Theme) -> f32 {
    let mut font = gpui::font(theme.font_sans.clone());
    font.weight = gpui::FontWeight::MEDIUM;
    let line = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        crate::typography::ui_rems(crate::typography::TEXT_XS).to_pixels(window.rem_size()),
        &[gpui::TextRun {
            len: text.len(),
            font,
            color: theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    f32::from(line.width()).ceil()
}

fn release_swipe(id: u64, cx: &mut App) {
    let Some(toast) = cx
        .global_mut::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id)
    else {
        return;
    };
    let swiped = toast.swipe;
    toast.swipe_from = None;
    if swiped >= SWIPE_THRESHOLD {
        dismiss(id, cx);
    } else if let Some(toast) = cx
        .global_mut::<ToastStore>()
        .toasts
        .iter_mut()
        .find(|toast| toast.id == id)
    {
        toast.swipe = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Host;

    impl gpui::Render for Host {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().size_full().children(render_toaster(window, cx))
        }
    }

    #[gpui::test]
    fn long_archive_error_keeps_its_action_visible_and_aligned(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::dark());
            cx.set_reduce_motion(true);
        });
        let (_, cx) = cx.add_window_view(|_, _| Host);
        let ran = Rc::new(std::cell::Cell::new(false));
        let action_ran = ran.clone();
        let diagnostic = format!(
            "Archive Git operation: fatal: gitfile does not point to a valid repository: /work/{}/.git\nMore Git output",
            "long-directory/".repeat(20),
        );
        cx.update(|_, cx| {
            error_with_action(
                cx,
                Some("Couldn’t archive session"),
                diagnostic.clone(),
                "session",
                "Force delete…",
                move |_, _| action_ran.set(true),
            );
            assert_eq!(messages(cx), [diagnostic]);
        });
        // The first draw measures the content, the second places the card.
        for _ in 0..2 {
            cx.update(|window, cx| crate::draw_test(window, cx));
        }
        let message = cx.debug_bounds("toast-message-1").unwrap();
        let action = cx.debug_bounds("toast-action-1").unwrap();
        let dismiss = cx.debug_bounds("toast-dismiss-1").unwrap();
        let stack = cx.debug_bounds("toaster").unwrap();
        assert!(message.size.height <= px(34.0));
        assert_eq!(dismiss.bottom(), message.top());
        assert_eq!(action.left(), message.left());
        assert!(action.bottom() < stack.bottom());

        cx.simulate_click(action.center(), gpui::Modifiers::default());
        assert!(ran.get());
        cx.update(|_, cx| assert!(messages(cx).is_empty()));
    }
}
