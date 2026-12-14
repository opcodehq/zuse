//! The short guided tour after onboarding: a few spotlight steps over the
//! real app (the setup chat when one opened, the sidebar, New chat, the
//! agent picker, the workspace switcher, Settings). Shown once per computer
//! (`tour_completed` in UI settings); replayed from Settings → General or
//! the command palette. Skippable at every step.
//!
//! Targets mark themselves with [`anchor`], an invisible layer that records
//! where they were painted; the overlay reads those bounds on the next frame.
//! A target that isn't on screen gets a centred card instead.
use crate::{
    icons::{self, icon},
    theme::Theme,
};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::HashMap};

/// What a tour step points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Anchor {
    /// The open setup chat's guide, above its composer.
    SetupChat,
    /// The sidebar's chats and projects.
    Sidebar,
    /// The sidebar's New chat button.
    NewChat,
    /// The composer's agent and model picker.
    AgentPicker,
    /// The workspace switcher at the bottom left.
    Workspace,
    /// The Settings button beside it.
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TourStep {
    pub anchor: Anchor,
    pub title: &'static str,
    pub body: &'static str,
}

const SETUP_CHAT: TourStep = TourStep {
    anchor: Anchor::SetupChat,
    title: "Your setup chat",
    body: "The setup agent reads your repositories and tells you what it wants to install, like Rust or Node. Send the message to start; nothing changes until you press Rebuild.",
};
const STEPS: [TourStep; 5] = [
    TourStep {
        anchor: Anchor::Sidebar,
        title: "Chats and projects",
        body: "Every chat lives here, grouped by project, whether it runs on this computer or in the cloud.",
    },
    TourStep {
        anchor: Anchor::NewChat,
        title: "Start a new chat",
        body: "Give an agent a task in any project. You can run several side by side.",
    },
    TourStep {
        anchor: Anchor::AgentPicker,
        title: "Pick the agent",
        body: "Choose the agent and model for each chat, and where it runs: here or on a cloud computer.",
    },
    TourStep {
        anchor: Anchor::Workspace,
        title: "Your workspace",
        body: "Switch workspaces and see usage here. Teammates share a workspace's repositories, agents and plan.",
    },
    TourStep {
        anchor: Anchor::Settings,
        title: "Settings",
        body: "Your base computer, plan, agents and plugins live in Settings. Replay this tour from Settings → General.",
    },
];

/// The steps for this computer: the setup chat first when onboarding
/// opened one.
pub fn steps(setup_chat: bool) -> Vec<TourStep> {
    setup_chat
        .then_some(SETUP_CHAT)
        .into_iter()
        .chain(STEPS)
        .collect()
}

/// Whether onboarding finishing should start the tour: once per computer.
pub fn starts_after_onboarding(completed: bool) -> bool {
    !completed
}

/// A running tour.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tour {
    steps: Vec<TourStep>,
    index: usize,
}

impl Tour {
    pub fn new(setup_chat: bool) -> Self {
        Self {
            steps: steps(setup_chat),
            index: 0,
        }
    }
    pub fn current(&self) -> TourStep {
        self.steps[self.index.min(self.steps.len() - 1)]
    }
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn len(&self) -> usize {
        self.steps.len()
    }
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
    pub fn last(&self) -> bool {
        self.index + 1 >= self.steps.len()
    }
    /// Moves on; returns `true` once the last step is done.
    pub fn next(&mut self) -> bool {
        if self.last() {
            return true;
        }
        self.index += 1;
        false
    }
    pub fn back(&mut self) {
        self.index = self.index.saturating_sub(1);
    }
    /// Starts at `index` (fixtures).
    pub fn at(mut self, index: usize) -> Self {
        self.index = index.min(self.steps.len() - 1);
        self
    }
}

thread_local! {
    /// Where each target was last painted. Parts of the app are cached
    /// views that skip painting when unchanged, so the last bounds stand.
    static ANCHORS: RefCell<HashMap<Anchor, Bounds<Pixels>>> = RefCell::new(HashMap::new());
}

/// An invisible layer filling its parent that records where `target` was
/// painted. Put it inside a `relative()` element.
pub fn anchor(target: Anchor) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let moved =
                ANCHORS.with(|anchors| anchors.borrow_mut().insert(target, bounds)) != Some(bounds);
            // The overlay drew from last frame's bounds: draw again.
            if moved && ACTIVE.with(|a| a.get()) {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

thread_local! {
    static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Where `target` was last painted, if it was.
fn bounds_of(target: Anchor) -> Option<Bounds<Pixels>> {
    ANCHORS
        .with(|anchors| anchors.borrow().get(&target).copied())
        .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
}

/// What the overlay's buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TourAction {
    Next,
    Back,
    Skip,
}

const CARD_WIDTH: f32 = 320.;
const GAP: f32 = 14.;
const PAD: f32 = 6.;

/// The tour's overlay over the whole window: a dim scrim with the target
/// lit, a ring around it and the step's card beside it.
pub fn overlay<T: 'static>(
    tour: &Tour,
    window: &mut Window,
    cx: &mut Context<T>,
    act: impl Fn(&mut T, TourAction, &mut Context<T>) + Copy + 'static,
) -> AnyElement {
    ACTIVE.with(|a| a.set(true));
    let theme = Theme::of(cx).clone();
    let viewport = window.viewport_size();
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let step = tour.current();
    let dim = if theme.appearance.is_light() {
        hsla(0., 0., 0., 0.32)
    } else {
        hsla(0., 0., 0., 0.58)
    };
    // The lime accent fades into a light page; ink reads on both.
    let ring = if theme.appearance.is_light() {
        theme.solid
    } else {
        theme.accent
    };
    let hole = bounds_of(step.anchor).map(|b| {
        let x = (f32::from(b.origin.x) - PAD).max(0.);
        let y = (f32::from(b.origin.y) - PAD).max(0.);
        let w = (f32::from(b.size.width) + PAD * 2.).min(vw - x);
        let h = (f32::from(b.size.height) + PAD * 2.).min(vh - y);
        (x, y, w, h)
    });
    let shade = |x: f32, y: f32, w: f32, h: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w.max(0.)))
            .h(px(h.max(0.)))
            .bg(dim)
    };
    let mut root = div()
        .id("tour")
        .key_context("Tour")
        .role(Role::Dialog)
        .aria_label(SharedString::from(format!("Tour: {}", step.title)))
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
            match event.keystroke.key.as_str() {
                "escape" => act(this, TourAction::Skip, cx),
                "right" | "enter" => act(this, TourAction::Next, cx),
                "left" => act(this, TourAction::Back, cx),
                _ => return,
            }
            cx.stop_propagation();
        }));
    let card_height = 176.;
    let (card_x, card_y) = match hole {
        Some((x, y, w, h)) => {
            root = root
                .child(shade(0., 0., vw, y))
                .child(shade(0., y + h, vw, vh - y - h))
                .child(shade(0., y, x, h))
                .child(shade(x + w, y, vw - x - w, h))
                // A soft halo, then the ring itself; both hollow so the
                // target shows through untinted.
                .child(
                    div()
                        .absolute()
                        .left(px(x - 3.))
                        .top(px(y - 3.))
                        .w(px(w + 6.))
                        .h(px(h + 6.))
                        .rounded(px(13.))
                        .border_3()
                        .border_color(ring.opacity(0.18)),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .rounded(px(10.))
                        .border_2()
                        .border_color(ring),
                );
            // Beside the target when there is room, else below or above it.
            let place_x = if x + w + GAP + CARD_WIDTH <= vw - 12. {
                x + w + GAP
            } else if x - GAP - CARD_WIDTH >= 12. {
                x - GAP - CARD_WIDTH
            } else {
                (x + w / 2. - CARD_WIDTH / 2.).clamp(12., (vw - CARD_WIDTH - 12.).max(12.))
            };
            let beside = place_x >= x + w || place_x + CARD_WIDTH <= x;
            let place_y = if beside {
                y.clamp(12., (vh - card_height - 12.).max(12.))
            } else if y + h + GAP + card_height <= vh {
                y + h + GAP
            } else {
                (y - GAP - card_height).max(12.)
            };
            (place_x, place_y)
        }
        None => {
            root = root.child(shade(0., 0., vw, vh));
            ((vw - CARD_WIDTH) / 2., (vh - card_height) / 2.)
        }
    };
    let index = tour.index();
    let count = tour.len();
    let last = tour.last();
    let mut dots = div().flex().items_center().gap(px(4.));
    for i in 0..count {
        dots = dots.child(
            div()
                .h(px(5.))
                .w(px(if i == index { 14. } else { 5. }))
                .rounded_full()
                .bg(if i == index {
                    theme.text
                } else {
                    theme.text_muted.opacity(0.35)
                }),
        );
    }
    let button = |id: &'static str, label: &'static str, primary: bool| {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .map(|v| {
                if primary {
                    v.bg(theme.solid)
                        .text_color(theme.on_solid)
                        .hover(|v| v.opacity(0.88))
                } else {
                    v.text_color(theme.text_muted)
                        .hover(|v| v.bg(theme.element_hover).text_color(theme.text))
                }
            })
            .child(label)
    };
    let card = div()
        .id("tour-card")
        .absolute()
        .left(px(card_x))
        .top(px(card_y))
        .w(px(CARD_WIDTH))
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(16.))
        .rounded(px(12.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.surface_dialog)
        .shadow(vec![BoxShadow {
            color: hsla(0., 0., 0., 0.28),
            offset: point(px(0.), px(12.)),
            blur_radius: px(32.),
            spread_radius: px(-6.),
            inset: false,
        }])
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_muted)
                        .child(format!("{} of {}", index + 1, count)),
                )
                .child(
                    div()
                        .id("tour-close")
                        .role(Role::Button)
                        .aria_label("Skip the tour")
                        .size(px(22.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|v| v.bg(theme.element_hover))
                        .child(
                            icon(icons::CLOSE)
                                .size(px(12.))
                                .text_color(theme.text_muted),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| act(this, TourAction::Skip, cx)),
                        ),
                ),
        )
        .child(
            div()
                .text_size(px(15.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_strong)
                .child(step.title),
        )
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(theme.text_muted)
                .child(step.body),
        )
        .child(
            div()
                .pt(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .child(dots)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(!last, |v| {
                            v.child(button("tour-skip", "Skip tour", false).on_click(
                                cx.listener(move |this, _, _, cx| act(this, TourAction::Skip, cx)),
                            ))
                        })
                        .when(index > 0, |v| {
                            v.child(button("tour-back", "Back", false).on_click(
                                cx.listener(move |this, _, _, cx| act(this, TourAction::Back, cx)),
                            ))
                        })
                        .child(
                            button("tour-next", if last { "Done" } else { "Next" }, true).on_click(
                                cx.listener(move |this, _, _, cx| act(this, TourAction::Next, cx)),
                            ),
                        ),
                ),
        );
    root.child(card).into_any_element()
}

/// The overlay is gone: anchors stop asking for redraws.
pub fn ended() {
    ACTIVE.with(|a| a.set(false));
}
