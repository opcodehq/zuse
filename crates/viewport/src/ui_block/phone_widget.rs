//! A widget an agent made for a phone's Home Screen, drawn the way the phone
//! draws it. It is put there from the phone, so the card says where.

use super::{UiBlockPalette, eid, icon, tabular};
use gpui::{prelude::*, *};
use zuse_protocol::phone_widgets::{
    ListItem, PhoneWidget, TextStyle, Tone, WidgetItem, valid_link,
};

/// The width of a medium widget on a phone.
const WIDTH: f32 = 340.;

// The look of Zuse's widgets on a phone: near-black in light and dark, and
// color only for work.
const CARD: u32 = 0x0d0d0c;
const TILE: u32 = 0x1c1c1a;
const TEXT: u32 = 0xfbfbf4;
const QUIET: u32 = 0x9b9b90;
/// Text on a color.
const INK: u32 = 0x141413;
const CITRON: u32 = 0xe6f451;
const GREEN: u32 = 0x5fdc93;

/// Of a tile that stands out: something needs a look.
fn alert(tone: Tone) -> Option<u32> {
    match tone {
        Tone::Neutral | Tone::Good => None,
        Tone::Warn => Some(0xff9f2e),
        Tone::Bad => Some(0xff7d6e),
    }
}

/// Of text on the card.
fn tint(tone: Tone, plain: u32) -> u32 {
    match tone {
        Tone::Good => GREEN,
        _ => alert(tone).unwrap_or(plain),
    }
}

fn line(size: f32, color: impl Into<Hsla>) -> Div {
    div()
        .min_w_0()
        .text_size(px(size))
        .line_height(px((size * 1.35).round()))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color.into())
}

fn tile(color: u32) -> Div {
    div()
        .min_w_0()
        .rounded(px(16.))
        .overflow_hidden()
        .bg(rgb(color))
}

/// `json` is the saved widget; one this build can't read asks for an update.
pub(super) fn card(p: &UiBlockPalette, json: &str, path: &str) -> AnyElement {
    let Ok(widget) = serde_json::from_str::<PhoneWidget>(json) else {
        return line(13., p.muted_foreground)
            .child("Update Zuse to see this widget.")
            .into_any_element();
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .min_w_0()
        .max_w(px(WIDTH))
        .child(
            div()
                .id(eid(path, "phone-widget"))
                .role(Role::Group)
                .aria_label(SharedString::from(widget.title.clone()))
                .flex()
                .flex_col()
                .gap(px(7.))
                .min_w_0()
                .p(px(7.))
                .rounded(px(22.))
                .border_1()
                .border_color(Hsla::from(rgb(TEXT)).opacity(0.1))
                .bg(rgb(CARD))
                .child(
                    line(15., rgb(TEXT))
                        .px(px(11.))
                        .pt(px(7.))
                        .pb(px(3.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(widget.title.clone()),
                )
                .children(
                    widget
                        .items
                        .iter()
                        .enumerate()
                        .filter_map(|(index, shown)| item(shown, &format!("{path}-{index}"))),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(4.))
                .child(icon("smartphone", 12., p.muted_foreground))
                .child(
                    line(12., p.muted_foreground)
                        .font_weight(FontWeight::NORMAL)
                        .child("Add it to your Home Screen in Zuse on your phone."),
                ),
        )
        .into_any_element()
}

fn item(shown: &WidgetItem, path: &str) -> Option<AnyElement> {
    Some(match shown {
        WidgetItem::Text { text, style, tone } => {
            let (size, weight, plain) = match style {
                TextStyle::Title => (20., FontWeight::SEMIBOLD, TEXT),
                TextStyle::Body => (14., FontWeight::MEDIUM, TEXT),
                TextStyle::Caption => (12., FontWeight::MEDIUM, QUIET),
            };
            line(size, rgb(tint(*tone, plain)))
                .px(px(11.))
                .py(px(2.))
                .font_weight(weight)
                .child(text.clone())
                .into_any_element()
        }
        WidgetItem::Number { value, label, tone } => {
            let full = alert(*tone);
            tile(full.unwrap_or(TILE))
                .flex()
                .flex_col()
                .px(px(13.))
                .pt(px(7.))
                .pb(px(9.))
                .child(
                    line(30., rgb(if full.is_some() { INK } else { TEXT }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(tabular())
                        .truncate()
                        .child(value.clone()),
                )
                .child(
                    line(12., rgb(if full.is_some() { INK } else { QUIET }))
                        .truncate()
                        .child(label.clone()),
                )
                .into_any_element()
        }
        WidgetItem::Gauge {
            label,
            value,
            text,
            tone,
        } => {
            let share = value.clamp(0., 1.);
            let text = text
                .clone()
                .unwrap_or_else(|| format!("{}%", (share * 100.).round()));
            gauge(
                label.clone().into(),
                text.into(),
                share as f32,
                alert(*tone).unwrap_or(CITRON),
            )
            .into_any_element()
        }
        WidgetItem::List { items } => div()
            .flex()
            .flex_col()
            .min_w_0()
            .children(
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| list_item(item, &format!("{path}-{index}"))),
            )
            .into_any_element(),
        WidgetItem::Button { label, link } => link_to(
            tile(TILE)
                .id(eid(path, "button"))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(40.))
                .px(px(13.))
                .child(
                    line(14., rgb(TEXT))
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(label.clone()),
                )
                .child(icon("arrow-up-right", 14., rgb(TEXT).into())),
            link.as_deref(),
            label,
        )
        .into_any_element(),
        WidgetItem::Row { items } => div()
            .flex()
            .gap(px(6.))
            .min_w_0()
            .children(items.iter().enumerate().filter_map(|(index, shown)| {
                let shown = item(shown, &format!("{path}-{index}"))?;
                Some(div().flex_1().min_w_0().child(shown))
            }))
            .into_any_element(),
        WidgetItem::Unknown => return None,
    })
}

const LANE: f32 = 42.;
const LANE_MARGIN: f32 = 13.;
const LABEL_SIZE: f32 = 14.;
const VALUE_SIZE: f32 = 13.;

/// A lane that fills up behind its name, with dots for what is being done now.
fn gauge(label: SharedString, value: SharedString, share: f32, color: u32) -> Div {
    let words = |color: u32| {
        div()
            .size_full()
            .px(px(LANE_MARGIN))
            .flex()
            .items_center()
            .gap(px(8.))
            .font_features(tabular())
            .child(
                line(LABEL_SIZE, rgb(color))
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(label.clone()),
            )
            .child(
                line(VALUE_SIZE, rgb(color))
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(value.clone()),
            )
    };
    tile(TILE)
        .relative()
        .h(px(LANE))
        .child(dots(label.clone(), value.clone(), share, color))
        .child(words(TEXT))
        .when(share > 0., |lane| {
            // The same words again, dark on the full part.
            lane.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(relative(share))
                    .overflow_hidden()
                    .rounded_l(px(16.))
                    .when(share >= 1., |full| full.rounded_r(px(16.)))
                    .bg(rgb(color))
                    .child(words(INK).w(relative(1. / share))),
            )
        })
}

/// Leaves out dots that would run through the words of the lane.
fn dots(label: SharedString, value: SharedString, share: f32, color: u32) -> impl IntoElement {
    const DOT: f32 = 3.;
    const ACROSS: usize = 13;
    /// When a dot of a four by four square shows: the higher, the denser it
    /// has to be there.
    const PATTERN: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let clear = move |bounds: Bounds<Pixels>, window: &mut Window| {
        let mut font = window.text_style().font();
        font.weight = FontWeight::SEMIBOLD;
        let mut width = |text: &SharedString, size: f32| {
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color: rgb(TEXT).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let text = window
                .text_system()
                .shape_line(text.clone(), px(size), &[run], None);
            f32::from(text.width())
        };
        let whole = f32::from(bounds.size.width);
        let from = whole * share;
        let until = from + DOT * ACROSS as f32;
        let label = LANE_MARGIN + width(&label, LABEL_SIZE);
        let value = whole - LANE_MARGIN - width(&value, VALUE_SIZE);
        share < 1. && label <= from && value >= until
    };
    canvas(
        move |bounds, window, _| clear(bounds, window),
        move |bounds, clear, window, _| {
            if !clear {
                return;
            }
            // Without a gap between the full part and the first dots.
            let left = bounds.left() + (bounds.size.width * share).floor();
            for row in 0..(LANE / DOT) as usize {
                for column in 0..ACROSS {
                    let density = 0.92 - 0.8 * (column as f32 + 0.5) / ACROSS as f32;
                    let shows = (f32::from(PATTERN[row % 4 * 4 + column % 4]) + 0.5) / 16.;
                    if density > shows {
                        let at = point(
                            left + px(column as f32 * DOT),
                            bounds.top() + px(row as f32 * DOT),
                        );
                        window.paint_quad(fill(
                            Bounds::new(at, size(px(DOT), px(DOT))),
                            rgb(color),
                        ));
                    }
                }
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn list_item(item: &ListItem, path: &str) -> AnyElement {
    // The tone is said once: by the detail, or by the text without one.
    let color = match (item.done, &item.detail) {
        (Some(true), _) => QUIET,
        (_, None) => tint(item.tone, TEXT),
        (_, Some(_)) => TEXT,
    };
    let row = div()
        .id(eid(path, "item"))
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w_0()
        .h(px(40.))
        .px(px(11.))
        .when_some(item.done, |row, done| {
            row.child(
                div()
                    .flex_none()
                    .size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(2.))
                    .map(|mark| {
                        if done {
                            mark.bg(rgb(CITRON))
                                .child(icon("check", 11., rgb(INK).into()))
                        } else {
                            mark.bg(Hsla::from(rgb(TEXT)).opacity(0.25))
                        }
                    }),
            )
        })
        .child(
            line(14., rgb(color))
                .flex_1()
                .truncate()
                .child(item.text.clone()),
        )
        .when_some(item.detail.clone(), |row, detail| {
            row.child(
                line(12., rgb(tint(item.tone, QUIET)))
                    .flex_none()
                    .max_w(relative(0.45))
                    .truncate()
                    .child(detail),
            )
        });
    link_to(row, item.link.as_deref(), &item.text).into_any_element()
}

/// Opens `link` in the browser. Without one, a tap on the phone opens the
/// chat, which is where the reader already is.
fn link_to(element: Stateful<Div>, link: Option<&str>, name: &str) -> Stateful<Div> {
    let Some(link) = link.filter(|link| valid_link(link)).map(str::to_owned) else {
        return element;
    };
    element
        .role(Role::Link)
        .aria_label(SharedString::from(name.to_owned()))
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.opacity(0.8))
        .on_click(move |_, _, cx| cx.open_url(&link))
}
