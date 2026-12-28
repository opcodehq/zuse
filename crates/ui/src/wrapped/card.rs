//! How a card looks: type and air on the website's colours, one thing moving
//! at a time and only as the card arrives.
use super::{State, Turn, Wrapped, WrappedEvent};
use crate::icons::{self, icon};
use crate::localization::message as tr;
use crate::theme::Theme;
use gpui::{prelude::*, *};
use std::time::Duration;
use zuse_i18n::messages::wrapped as text;
use zuse_protocol::presentation::intern_mascots::{COLORS, MASCOTS};
use zuse_protocol::wrapped::{Card, CardKind, Chart, InternFace, Rank, Story};
use zuse_viewport::dither_columns::{Column, columns};
use zuse_viewport::intern_avatar;
use zuse_viewport::tooltip::TooltipExt as _;

/// The widest a card gets.
const WIDTH: f32 = 760.;
const CHART: f32 = 132.;
/// The shape of the picture, width over height.
const PICTURE: f32 = 0.8;

/// The website's colours, light and dark, and the one card set on the accent.
#[derive(Clone, Copy)]
struct Look {
    ground: Hsla,
    ink: Hsla,
    muted: Hsla,
    /// Tracks, borders and quiet columns.
    line: Hsla,
    /// What the card points at.
    mark: Hsla,
    /// The accent is too pale for paper by itself: there it goes under ink or
    /// inside a line of it.
    outline: Option<Hsla>,
    /// Space between things and size of pictures, 1 in a window tall enough
    /// and less in a shorter one.
    air: f32,
}

const ACCENT: u32 = 0xe6f451;
const ACCENT_INK: u32 = 0x10110c;

impl Look {
    fn of(dark: bool, kind: Option<CardKind>, height: Pixels) -> Self {
        let air = (f32::from(height) / 860.).clamp(0.6, 1.);
        let color = |hex: u32| Hsla::from(rgb(hex));
        if kind == Some(CardKind::Time) {
            let ink = color(ACCENT_INK);
            return Self {
                ground: color(ACCENT),
                ink,
                muted: ink.opacity(0.72),
                line: ink.opacity(0.18),
                mark: ink,
                outline: None,
                air,
            };
        }
        if dark {
            Self {
                ground: color(0x101010),
                ink: color(0xefefef),
                muted: color(0xb9b9b9),
                line: white().opacity(0.16),
                mark: color(ACCENT),
                outline: None,
                air,
            }
        } else {
            Self {
                ground: color(0xf2f2ef),
                ink: color(0x0d0d0e),
                muted: color(0x5f5f64),
                line: color(0x0d0d0e).opacity(0.14),
                mark: color(ACCENT),
                outline: Some(color(0x0d0d0e)),
                air,
            }
        }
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

/// Rises into place, `order` steps after the card appears.
fn arrive(el: Div, page: usize, order: u32) -> AnyElement {
    let wait = order as f32 * 110.;
    let run = 620.;
    let whole = wait + run;
    el.with_animation(
        ("wrapped-arrive", page * 16 + order as usize),
        Animation::new(Duration::from_millis(whole as u64)),
        move |el, t| {
            let t = settle(((t * whole - wait) / run).clamp(0., 1.));
            el.opacity(t).top(px((1. - t) * 18.))
        },
    )
    .into_any_element()
}

/// Fast at first, then a long, quiet stop.
fn settle(t: f32) -> f32 {
    1. - (1. - t).powi(4)
}

impl Render for Wrapped {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size();
        let card = match &self.state {
            State::Told { story, .. } => story.cards.get(self.at),
            _ => None,
        };
        let dark = Theme::of(cx).appearance.is_dark();
        let look = Look::of(dark, card.map(|card| card.kind), room.height);
        let page = match &self.state {
            State::Loading(_) => self.message(tr(cx, text::loading), None, None, look),
            State::Failed(error) => {
                let retry = self
                    .button("wrapped-retry", tr(cx, text::retry), true, look)
                    .on_click(press(cx, |this, cx| this.load(cx)));
                let title = tr(cx, text::failed_title);
                self.message(title, Some(error.clone()), Some(retry), look)
            }
            State::Told { story, .. } if story.cards.is_empty() => {
                let least = zuse_protocol::wrapped::ENOUGH_TURNS;
                let year = self.year.to_string();
                let detail = tr(cx, |l| text::empty_detail(l, least, year));
                self.message(tr(cx, text::empty_title), Some(detail.into()), None, look)
                    .child(self.notes(story, look))
            }
            State::Told { story, .. } => match card {
                Some(card) => self.card(card, story, look, room),
                None => self.share(story, look, room, cx),
            },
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
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(look.ground)
            .text_color(look.ink)
            .child(self.header(look, cx))
            .child(
                // In the middle, or scrolled when the window is too short.
                div()
                    .id("wrapped-stage")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(WIDTH + 80.))
                    .px(px(40.))
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .child(page.my_auto().flex_none()),
            )
            .child(self.footer(look, cx))
    }
}

impl Wrapped {
    /// How far the story has come, and the way out.
    fn header(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let bars = (0..self.pages()).map(|page| {
            let told = if page <= self.at { look.ink } else { look.line };
            div().h(px(3.)).flex_1().rounded_full().bg(told)
        });
        let close = tr(cx, text::close);
        div()
            .w_full()
            .max_w(px(WIDTH + 80.))
            .px(px(40.))
            .pt(px(Theme::TITLEBAR_HEIGHT + 20.))
            .flex()
            .items_center()
            .gap(px(20.))
            .child(div().flex_1().flex().gap(px(5.)).children(bars))
            .child(
                self.control("wrapped-close", close, look)
                    .size(px(32.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(icons::CLOSE).size(px(14.)).text_color(look.ink))
                    .on_click(press(cx, |_, cx| cx.emit(WrappedEvent::Close))),
            )
    }

    fn footer(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let pages = self.pages();
        let first = self.at == 0;
        let last = self.at + 1 >= pages;
        let (back, next) = (tr(cx, text::back), tr(cx, text::next));
        let step = |id, label, image, turn, cx: &mut Context<Self>| {
            self.control(id, label, look)
                .size(px(44.))
                .rounded_full()
                .border_1()
                .border_color(look.line)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(image).size(px(18.)).text_color(look.ink))
                .on_click(press(cx, move |this, cx| this.turn(turn, cx)))
        };
        div()
            .w_full()
            .max_w(px(WIDTH + 80.))
            .h(px(104.))
            .px(px(40.))
            .pb(px(32.))
            .flex()
            .items_end()
            .justify_between()
            .gap(px(24.))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(look.muted)
                    .child(tr(cx, text::private)),
            )
            .when(pages > 0, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.))
                        .children(
                            (!first).then(|| {
                                step("wrapped-back", back, icons::ARROW_LEFT, Turn::Back, cx)
                            }),
                        )
                        .children((!last).then(|| {
                            step("wrapped-next", next, icons::ARROW_RIGHT, Turn::Next, cx)
                        })),
                )
            })
    }

    /// A quiet button that is only a picture.
    fn control(&self, id: &'static str, label: String, look: Look) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .tab_index(0)
            .cursor_pointer()
            .hover(move |el| el.bg(look.line))
            .focus_visible(move |el| el.border_1().border_color(look.ink))
            .tip(label)
    }

    fn button(&self, id: &'static str, label: String, main: bool, look: Look) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .tab_index(0)
            .cursor_pointer()
            .h(px(44.))
            .px(px(20.))
            .rounded_full()
            .border_1()
            .border_color(if main { rgb(ACCENT).into() } else { look.line })
            .flex()
            .items_center()
            .text_size(px(15.))
            .font_weight(FontWeight::MEDIUM)
            .map(|el| {
                if main {
                    el.bg(rgb(ACCENT))
                        .text_color(rgb(ACCENT_INK))
                        .hover(|el| el.opacity(0.88))
                } else {
                    el.hover(move |el| el.bg(look.line))
                }
            })
            .focus_visible(move |el| el.border_color(look.ink))
            .child(label)
    }

    fn message(
        &self,
        title: String,
        detail: Option<SharedString>,
        action: Option<Stateful<Div>>,
        look: Look,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(20.))
            .child(div().text_size(px(40.)).line_height(px(46.)).child(title))
            .children(detail.filter(|detail| !detail.is_empty()).map(|detail| {
                div()
                    .max_w(px(520.))
                    .text_size(px(17.))
                    .line_height(px(27.))
                    .text_color(look.muted)
                    .child(detail)
            }))
            .children(action)
    }

    fn card(&self, card: &Card, story: &Story, look: Look, room: Size<Pixels>) -> Div {
        let page = self.at;
        let opening = card.kind == CardKind::Opening;
        let across = f32::from(room.width).min(WIDTH + 80.) - 80.;
        // Long figures, such as a model's name, are set smaller to stay on a line.
        let letters = card.figure.chars().count().max(3) as f32;
        let largest = if opening { 220. } else { 150. };
        let tall = f32::from(room.height) * 0.26 * look.air;
        // The year stands out in the accent, or on it where that is too pale.
        let block = opening && look.outline.is_some();
        let pad = if block { 0.16 } else { 0. };
        let size = (across / (letters * 0.6 + 2. * pad)).min(largest).min(tall);
        div()
            .relative()
            .flex()
            .flex_col()
            .child(arrive(
                div()
                    .relative()
                    .text_size(px(24.))
                    .line_height(px(32.))
                    .text_color(look.muted)
                    .child(card.lead.clone()),
                page,
                0,
            ))
            .child(arrive(
                div()
                    .relative()
                    .mt(px(if block { 16. } else { 8. }))
                    .when(block, |el| el.mb(px(8.)))
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_x(px(18.))
                    .child(
                        div()
                            .text_size(px(size))
                            .line_height(relative(1.08))
                            .font_weight(FontWeight::MEDIUM)
                            .map(|el| match (block, opening) {
                                (true, _) => el
                                    .px(px(size * pad))
                                    .rounded(px(size * 0.12))
                                    .bg(look.mark)
                                    .text_color(rgb(ACCENT_INK)),
                                (_, true) => el.text_color(look.mark),
                                _ => el,
                            })
                            .child(card.figure.clone()),
                    )
                    .children((!card.unit.is_empty()).then(|| {
                        // On the figure's baseline: Geist's sits this far above
                        // the bottom of each line box.
                        let lift = (size * 0.185 - 9.8).max(0.);
                        div()
                            .pb(px(lift))
                            .text_size(px(40.))
                            .line_height(px(48.))
                            .child(card.unit.clone())
                    })),
                page,
                1,
            ))
            .children((!card.detail.is_empty()).then(|| {
                arrive(
                    div()
                        .relative()
                        .mt(px(14.))
                        .max_w(px(560.))
                        .text_size(px(19.))
                        .line_height(px(29.))
                        .text_color(look.muted)
                        .child(card.detail.clone()),
                    page,
                    2,
                )
            }))
            .children(card.chart.as_ref().map(|chart| {
                let chart = match chart {
                    Chart::Columns {
                        values,
                        marked,
                        from,
                        to,
                    } => self.columns(values, *marked, from, to, look),
                    Chart::Ranking { rows } => self.ranking(rows, look),
                    Chart::Interns { rows } => {
                        let rows = rows.iter().map(|row| (&row.face, Some(row.value.clone())));
                        self.faces(rows, 112. * look.air, look)
                    }
                };
                arrive(
                    div().relative().mt(px(44. * look.air)).child(chart),
                    page,
                    3,
                )
            }))
            .when(opening, |el| {
                el.child(arrive(
                    div()
                        .relative()
                        .mt(px(44. * look.air))
                        .child(self.cast(story, look)),
                    page,
                    3,
                ))
                .child(arrive(
                    self.notes(story, look).mt(px(32. * look.air)),
                    page,
                    4,
                ))
            })
    }

    fn notes(&self, story: &Story, look: Look) -> Div {
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(14.))
            .line_height(px(22.))
            .text_color(look.muted)
            .children(story.notes.iter().cloned())
    }

    /// The user's own Interns, or a few of the house's.
    fn cast(&self, story: &Story, look: Look) -> Div {
        let own: Vec<_> = story
            .cards
            .iter()
            .filter_map(|card| match &card.chart {
                Some(Chart::Interns { rows }) => Some(rows.iter().map(|row| row.face.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        let cast = if own.is_empty() {
            let house = MASCOTS.iter().zip(COLORS).step_by(2).take(4);
            house
                .map(|(mascot, color)| InternFace {
                    name: String::new(),
                    avatar: zuse_protocol::interns::InternAvatar {
                        mascot: mascot.id.into(),
                        color: color.id.into(),
                    },
                    image: None,
                })
                .collect()
        } else {
            own
        };
        self.faces(cast.iter().map(|face| (face, None)), 88. * look.air, look)
    }

    fn faces<'a>(
        &self,
        faces: impl Iterator<Item = (&'a InternFace, Option<String>)>,
        size: f32,
        look: Look,
    ) -> Div {
        div()
            .flex()
            .gap(px(size * 0.28))
            .children(faces.map(|(face, value)| {
                let named = value.is_some();
                let picture = intern_avatar::InternFace {
                    image: face.image.clone().map(SharedString::from),
                    ..intern_avatar::InternFace::mascot(face.avatar.clone())
                };
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(intern_avatar::intern_face(&picture, size))
                    .when(named, |el| {
                        el.child(
                            div()
                                .mt(px(8.))
                                .max_w(px(size * 1.2))
                                .truncate()
                                .text_size(px(16.))
                                .child(face.name.clone()),
                        )
                    })
                    .children(
                        value.map(|value| {
                            div().text_size(px(14.)).text_color(look.muted).child(value)
                        }),
                    )
            }))
    }

    fn columns(&self, values: &[u32], marked: usize, from: &str, to: &str, look: Look) -> Div {
        let most = values.iter().copied().max().unwrap_or(0);
        let data = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let marked = index == marked;
                let color = if marked { look.mark } else { look.muted };
                Column {
                    segments: vec![(f64::from(*value), color)],
                    outline: look.outline.filter(|_| marked),
                    label: value.to_string().into(),
                }
            })
            .collect();
        let edge = |text: &str| div().child(text.to_owned());
        div()
            .child(columns(
                "wrapped-columns",
                data,
                f64::from(most),
                CHART * look.air,
                look.line,
                look.line.opacity(0.4),
            ))
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .justify_between()
                    .text_size(px(14.))
                    .text_color(look.muted)
                    .child(edge(from))
                    .child(edge(to)),
            )
    }

    fn ranking(&self, rows: &[Rank], look: Look) -> Div {
        div()
            .max_w(px(560.))
            .flex()
            .flex_col()
            .gap(px(16. * look.air))
            .children(rows.iter().enumerate().map(|(index, row)| {
                let first = index == 0;
                let color = if first { look.mark } else { look.muted };
                let outline = look.outline.filter(|_| first);
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(16.))
                            .child(div().truncate().child(row.label.clone()))
                            .child(div().text_color(look.muted).child(row.value.clone())),
                    )
                    .child(
                        div().h(px(6.)).w_full().rounded_full().bg(look.line).child(
                            div()
                                .h_full()
                                .w(relative(row.share))
                                .rounded_full()
                                .bg(color)
                                .when_some(outline, |el, line| el.border_1().border_color(line)),
                        ),
                    )
            }))
    }

    fn share(&self, story: &Story, look: Look, room: Size<Pixels>, cx: &mut Context<Self>) -> Div {
        let State::Told {
            picture: Some(picture),
            ..
        } = &self.state
        else {
            let failed = tr(cx, text::save_failed);
            return self.message(failed, None, None, look);
        };
        let height = (f32::from(room.height) - 260.).clamp(160., 560.);
        let (to_save, to_copy) = (picture.clone(), picture.clone());
        let save = self
            .button("wrapped-save", tr(cx, text::save_image), true, look)
            .on_click(press(cx, move |this, cx| this.save(to_save.clone(), cx)));
        let copy = self
            .button("wrapped-copy", tr(cx, text::copy_image), false, look)
            .on_click(press(cx, move |this, cx| this.copy(&to_copy, cx)));
        let outcome = self.outcome.as_ref().map(|outcome| {
            let color = if outcome.failed {
                Theme::of(cx).danger
            } else {
                look.muted
            };
            div()
                .id("wrapped-outcome")
                .role(Role::Status)
                .text_size(px(15.))
                .text_color(color)
                .child(outcome.text.clone())
        });
        let shown = div()
            .id("wrapped-picture")
            .role(Role::Image)
            .aria_label(story.picture_alt.clone())
            .flex_none()
            .h(px(height))
            .w(px(height * PICTURE))
            .rounded(px(18.))
            .overflow_hidden()
            .border_1()
            .border_color(look.line)
            .child(img(picture.clone()).size_full().rounded(px(18.)));
        let words = div()
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .text_size(px(44.))
                    .line_height(px(48.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr(cx, text::share_title)),
            )
            .child(
                div()
                    .text_size(px(17.))
                    .line_height(px(27.))
                    .text_color(look.muted)
                    .child(tr(cx, text::share_detail)),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .flex_wrap()
                    .gap(px(10.))
                    .child(save)
                    .child(copy),
            )
            .children(outcome);
        div()
            .flex()
            .items_center()
            .gap(px(56.))
            .child(arrive(div().relative().child(shown), self.at, 0))
            .child(arrive(words, self.at, 1))
    }
}
