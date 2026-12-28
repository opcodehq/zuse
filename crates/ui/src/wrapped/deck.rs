//! How the deck looks: the card in the middle, its neighbours peeking in from
//! the sides, and the whole window tinted to go with it.
use super::{Poster, Slide, State, Turn, Wrapped, WrappedEvent};
use crate::icons::{self, icon};
use crate::localization::message as tr;
use crate::theme::Theme;
use gpui::{prelude::*, *};
use std::sync::Arc;
use zuse_i18n::messages::wrapped as text;
use zuse_protocol::interns::InternAvatar;
use zuse_protocol::presentation::intern_mascots::Mood;
use zuse_viewport::intern_avatar::{InternFace, intern_face};
use zuse_viewport::tooltip::TooltipExt as _;

/// The shape of a card, width over height.
const SHAPE: f32 = 0.8;
/// Above the cards: the title bar, how far the story has come and air.
const ABOVE: f32 = Theme::TITLEBAR_HEIGHT + 68.;
/// Below them: the buttons, three lines of small print and air.
const BELOW: f32 = 162.;
/// Around whatever is not a card.
const QUIET: u32 = 0x743fe5;
const ACCENT: u32 = 0xe6f451;
const ACCENT_INK: u32 = 0x10110c;

/// What stands on the tinted window.
#[derive(Clone, Copy)]
struct Look {
    dark: bool,
    ink: Hsla,
    muted: Hsla,
    line: Hsla,
}

impl Look {
    fn of(dark: bool) -> Self {
        let ink = if dark {
            white()
        } else {
            rgb(ACCENT_INK).into()
        };
        Self {
            dark,
            ink,
            muted: ink.opacity(0.72),
            line: ink.opacity(0.2),
        }
    }

    /// The window around a card: its colour, deep in the dark theme and pale
    /// in the light one.
    fn tint(self, color: u32) -> Rgba {
        let (base, share) = if self.dark {
            (0x0b0b0c, 0.26)
        } else {
            (0xffffff, 0.34)
        };
        blend(rgb(base), rgb(color), share)
    }
}

fn blend(from: Rgba, to: Rgba, share: f32) -> Rgba {
    let part = |from: f32, to: f32| from + (to - from) * share;
    Rgba {
        r: part(from.r, to.r),
        g: part(from.g, to.g),
        b: part(from.b, to.b),
        a: 1.,
    }
}

/// A press that stays with its button instead of also turning the card.
fn press(
    cx: &mut Context<Wrapped>,
    act: impl Fn(&mut Wrapped, &mut Context<Wrapped>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |this, _, _, cx| {
        cx.stop_propagation();
        act(this, cx);
    })
}

/// The deck with `position` in the middle, a fraction while it slides.
fn deck(cards: &[Poster], position: f32, look: Look, room: Size<Pixels>) -> Div {
    let (across, down) = (f32::from(room.width), f32::from(room.height));
    let height = (down - ABOVE - BELOW).min(across * 0.8 / SHAPE).max(120.);
    let middle = (across / 2., ABOVE + (down - ABOVE - BELOW) / 2.);
    let last = cards.len() - 1;
    let before = (position.max(0.) as usize).min(last);
    let after = (before + 1).min(last);
    let tint = blend(
        look.tint(cards[before].tint),
        look.tint(cards[after].tint),
        position.clamp(0., last as f32) - before as f32,
    );
    // Only the cards in sight, the nearest one on top.
    let away = |index: usize| (index as f32 - position).abs();
    let mut shown: Vec<_> = (0..cards.len())
        .filter(|index| away(*index) < 2.6)
        .collect();
    shown.sort_by(|a, b| away(*b).total_cmp(&away(*a)));
    let shown = shown.into_iter().map(|index| {
        let card = &cards[index];
        let offset = index as f32 - position;
        let far = offset.abs().min(1.);
        let tall = height * (1. - 0.14 * far);
        let wide = tall * SHAPE;
        let x = middle.0 + offset * (height * SHAPE * 0.93 + 32.);
        let radius = px(wide * 0.045);
        div()
            .id(("wrapped-card", index))
            .role(Role::Image)
            .aria_label(card.alt.clone())
            .absolute()
            .left(px(x - wide / 2.))
            .top(px(middle.1 - tall / 2.))
            .w(px(wide))
            .h(px(tall))
            .rounded(radius)
            .opacity(1. - 0.55 * far)
            .shadow(vec![BoxShadow {
                color: black().opacity(0.28 * (1. - far)),
                offset: point(px(0.), px(18.)),
                blur_radius: px(48.),
                spread_radius: px(0.),
                inset: false,
            }])
            .child(img(card.image.clone()).size_full().rounded(radius))
    });
    div()
        .absolute()
        .inset_0()
        .overflow_hidden()
        .bg(tint)
        .children(shown)
}

impl Render for Wrapped {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size();
        let look = Look::of(Theme::of(cx).appearance.is_dark());
        let stage = match &self.state {
            State::Told(told) if !told.cards.is_empty() => {
                self.stage(told.cards.clone(), look, room)
            }
            State::Told(_) => {
                let least = zuse_protocol::wrapped::ENOUGH_TURNS;
                let year = self.year.to_string();
                let detail = tr(cx, |l| text::empty_detail(l, least, year));
                message(
                    &[("napper", "teal", Mood::Resting)],
                    tr(cx, text::empty_title),
                    Some(detail.into()),
                    look,
                )
                .into_any_element()
            }
            State::Loading(_) => message(
                &[
                    ("hex", "teal", Mood::Working),
                    ("ace", "coral", Mood::Working),
                    ("bones", "violet", Mood::Working),
                ],
                tr(cx, text::loading),
                None,
                look,
            )
            .into_any_element(),
            State::Failed(error) => message(
                &[("dew", "blue", Mood::Blocked)],
                tr(cx, text::failed_title),
                Some(error.clone()),
                look,
            )
            .child(
                button("wrapped-retry", tr(cx, text::retry), true, look)
                    .on_click(press(cx, |this, cx| this.load(cx))),
            )
            .into_any_element(),
        };
        let width = f32::from(room.width);
        div()
            .id("wrapped")
            .role(Role::Dialog)
            .aria_label(tr(cx, |l| text::title(l, self.year.to_string())))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                let x = f32::from(event.delta.pixel_delta(px(16.)).x);
                if let Some(turn) = this.swipe.moved(x, std::time::Instant::now()) {
                    this.turn(turn, cx);
                }
            }))
            // The left third goes back, the rest goes on, as in any story.
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus(window, cx);
                let back = f32::from(event.position().x) < width / 3.;
                this.turn(if back { Turn::Back } else { Turn::Next }, cx);
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .bg(look.tint(QUIET))
            .text_color(look.ink)
            .child(stage)
            .child(self.header(look, cx))
            .child(self.footer(look, cx))
    }
}

impl Wrapped {
    fn stage(&self, cards: Arc<[Poster]>, look: Look, room: Size<Pixels>) -> AnyElement {
        let (at, slide) = (self.at, self.slide);
        div()
            .absolute()
            .inset_0()
            .with_animation(
                ("wrapped-slide", slide.count),
                Animation::new(Slide::TIME),
                move |el, run| el.child(deck(&cards, slide.after(at, run), look, room)),
            )
            .into_any_element()
    }

    /// How far the story has come, and the way out.
    fn header(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let bars = (0..self.cards().len()).map(|card| {
            let told = if card <= self.at { look.ink } else { look.line };
            div().h(px(3.)).flex_1().rounded_full().bg(told)
        });
        // Without cards there are no bars, and the way out is in the corner.
        let told = !self.cards().is_empty();
        div()
            .relative()
            .w_full()
            .when(told, |el| el.max_w(px(760.)))
            .px(px(32.))
            .pt(px(Theme::TITLEBAR_HEIGHT + 12.))
            .flex()
            .items_center()
            .gap(px(20.))
            .child(div().flex_1().flex().gap(px(5.)).children(bars))
            .child(
                round("wrapped-close", tr(cx, text::close), icons::CLOSE, look)
                    .on_click(press(cx, |_, cx| cx.emit(WrappedEvent::Close))),
            )
    }

    /// What to do with the card, and below it what to know about it.
    fn footer(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let cards = self.cards().len();
        let actions = (cards > 0).then(|| {
            let (first, last) = (self.at == 0, self.at + 1 == cards);
            let back = round("wrapped-back", tr(cx, text::back), icons::ARROW_LEFT, look)
                .map(|el| if first { el.invisible() } else { el })
                .on_click(press(cx, |this, cx| this.turn(Turn::Back, cx)));
            let next = round("wrapped-next", tr(cx, text::next), icons::ARROW_RIGHT, look)
                .map(|el| if last { el.invisible() } else { el })
                .on_click(press(cx, |this, cx| this.turn(Turn::Next, cx)));
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(back)
                .child(
                    button("wrapped-post", tr(cx, text::post_on_x), true, look)
                        .on_click(press(cx, Self::post)),
                )
                .child(
                    button("wrapped-copy", tr(cx, text::copy_image), false, look)
                        .on_click(press(cx, Self::copy)),
                )
                .child(
                    button("wrapped-save", tr(cx, text::save_image), false, look)
                        .on_click(press(cx, Self::save)),
                )
                .child(next)
        });
        div()
            .relative()
            .w_full()
            .px(px(32.))
            .pb(px(18.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(14.))
            .children(actions)
            .child(self.small_print(look, cx))
    }

    /// How the last press went, or else where the numbers come from.
    fn small_print(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let print = div()
            .h(px(54.))
            .max_w(px(680.))
            .text_size(px(13.))
            .line_height(px(18.))
            .text_center()
            .text_color(look.muted);
        if let Some(outcome) = &self.outcome {
            let color = if outcome.failed {
                Theme::of(cx).danger
            } else {
                look.ink
            };
            let said = div()
                .id("wrapped-outcome")
                .role(Role::Status)
                .text_color(color)
                .child(outcome.text.clone());
            return print.child(said);
        }
        let State::Told(told) = &self.state else {
            return print.child(tr(cx, text::private));
        };
        if self.explained {
            return print.child(told.notes.join(" "));
        }
        let line = if self.at == 0 && !told.missing.is_empty() {
            told.missing.clone()
        } else {
            tr(cx, text::private)
        };
        let how = tr(cx, text::how);
        print
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_x(px(8.))
            .child(line)
            .child(
                div()
                    .id("wrapped-how")
                    .role(Role::Button)
                    .aria_label(how.clone())
                    .tab_index(0)
                    .h(px(18.))
                    .cursor_pointer()
                    .underline()
                    .hover(move |el| el.text_color(look.ink))
                    .focus_visible(move |el| el.text_color(look.ink))
                    .child(how)
                    .on_click(press(cx, |this, cx| {
                        this.explained = true;
                        cx.notify();
                    })),
            )
    }
}

/// A quiet button that is only a picture.
fn round(id: &'static str, label: String, image: &'static str, look: Look) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .size(px(40.))
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |el| el.bg(look.line))
        .focus_visible(move |el| el.border_color(look.ink))
        .tip(label)
        .child(icon(image).size(px(16.)).text_color(look.ink))
}

fn button(id: &'static str, label: String, main: bool, look: Look) -> Stateful<Div> {
    let (ground, ink): (Hsla, Hsla) = match (main, look.dark) {
        (true, true) => (rgb(ACCENT).into(), rgb(ACCENT_INK).into()),
        (true, false) => (look.ink, white()),
        (false, _) => (look.ink.opacity(0.1), look.ink),
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .cursor_pointer()
        .h(px(40.))
        .px(px(18.))
        .rounded_full()
        .border_1()
        .border_color(transparent_black())
        .bg(ground)
        .text_color(ink)
        .flex()
        .items_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .hover(|el| el.opacity(0.86))
        .focus_visible(move |el| el.border_color(look.ink))
        .child(label)
}

/// In place of the cards while there are none, with someone to look at.
fn message(
    cast: &[(&str, &str, Mood)],
    title: String,
    detail: Option<SharedString>,
    look: Look,
) -> Div {
    let faces = cast.iter().map(|(mascot, color, mood)| {
        let face = InternFace::mascot(InternAvatar {
            mascot: (*mascot).into(),
            color: (*color).into(),
        });
        intern_face(&face.with_mood(*mood), 132.)
    });
    div()
        .absolute()
        .inset_0()
        .px(px(40.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(20.))
        .text_center()
        .child(div().flex().children(faces))
        .child(
            div()
                .text_size(px(36.))
                .line_height(px(42.))
                .font_weight(FontWeight::MEDIUM)
                .child(title),
        )
        .children(detail.filter(|detail| !detail.is_empty()).map(|detail| {
            div()
                .max_w(px(480.))
                .text_size(px(16.))
                .line_height(px(25.))
                .text_color(look.muted)
                .child(detail)
        }))
}
