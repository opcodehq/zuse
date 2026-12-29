//! A widget an agent made for a phone's Home Screen, drawn the way the phone
//! draws it. It is put there from the phone, so the card says where.

use super::{UiBlockPalette, eid, icon, tabular};
use gpui::{prelude::*, *};
use zuse_protocol::phone_widgets::{
    ListItem, PhoneWidget, TextStyle, Tone, WidgetItem, valid_link,
};

/// The width of a medium widget on a phone.
const WIDTH: f32 = 340.;

fn tint(p: &UiBlockPalette, tone: Tone, plain: Hsla) -> Hsla {
    match tone {
        Tone::Neutral => plain,
        Tone::Good => p.success,
        Tone::Warn => p.warning,
        Tone::Bad => p.destructive,
    }
}

/// Only what needs a person stands out in a list.
fn alert(tone: Tone) -> Tone {
    match tone {
        Tone::Warn | Tone::Bad => tone,
        Tone::Neutral | Tone::Good => Tone::Neutral,
    }
}

/// Whether an item is drawn as rows with a thin line above each.
fn ruled(item: Option<&WidgetItem>) -> bool {
    matches!(
        item,
        Some(WidgetItem::List { .. } | WidgetItem::Button { .. })
    )
}

fn row(p: &UiBlockPalette, id: ElementId) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w_0()
        .h(px(42.))
        .border_t_1()
        .border_color(p.border)
}

fn line(size: f32, color: Hsla) -> Div {
    div()
        .min_w_0()
        .text_size(px(size))
        .line_height(px((size * 1.35).round()))
        .text_color(color)
}

/// `json` is the saved widget; one this build can't read asks for an update.
pub(super) fn card(p: &UiBlockPalette, json: &str, path: &str) -> AnyElement {
    let Ok(widget) = serde_json::from_str::<PhoneWidget>(json) else {
        return line(13., p.muted_foreground)
            .child("Update Zuse to see this widget.")
            .into_any_element();
    };
    let items = widget
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, shown)| {
            let drawn = item(p, shown, &format!("{path}-{index}"))?;
            // The lines of a list go on into a button below it.
            let above = index
                .checked_sub(1)
                .and_then(|above| widget.items.get(above));
            let joins = matches!(shown, WidgetItem::Button { .. }) && ruled(above);
            Some(
                div()
                    .min_w_0()
                    .when(!joins, |space| space.pt(px(14.)))
                    .child(drawn),
            )
        });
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
                .min_w_0()
                .px(px(18.))
                .pt(px(16.))
                // A line has room of its own below it.
                .pb(px(if ruled(widget.items.last()) { 4. } else { 18. }))
                .rounded(px(20.))
                .border_1()
                .border_color(p.border)
                .bg(p.card)
                .child(
                    line(13., p.foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(widget.title.clone()),
                )
                .children(items),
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
                        .child("Add it to your Home Screen in Zuse on your phone."),
                ),
        )
        .into_any_element()
}

fn item(p: &UiBlockPalette, shown: &WidgetItem, path: &str) -> Option<AnyElement> {
    Some(match shown {
        WidgetItem::Text { text, style, tone } => {
            let (size, weight, plain) = match style {
                TextStyle::Title => (19., FontWeight::SEMIBOLD, p.foreground),
                TextStyle::Body => (14., FontWeight::NORMAL, p.foreground),
                TextStyle::Caption => (12., FontWeight::NORMAL, p.muted_foreground),
            };
            line(size, tint(p, *tone, plain))
                .font_weight(weight)
                .child(text.clone())
                .into_any_element()
        }
        WidgetItem::Number { value, label, tone } => div()
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                line(34., tint(p, *tone, p.foreground))
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(value.clone()),
            )
            .child(
                line(12., p.muted_foreground)
                    .truncate()
                    .child(label.clone()),
            )
            .into_any_element(),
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
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.))
                        .min_w_0()
                        .child(line(12., p.foreground).truncate().child(label.clone()))
                        .child(
                            line(12., p.muted_foreground)
                                .flex_none()
                                .font_features(tabular())
                                .child(text),
                        ),
                )
                .child(
                    div()
                        .h(px(6.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(p.muted)
                        .child(
                            div()
                                .h_full()
                                .w(relative(share as f32))
                                .rounded_full()
                                .bg(tint(p, alert(*tone), p.foreground)),
                        ),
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
                    .map(|(index, item)| list_item(p, item, &format!("{path}-{index}"))),
            )
            .into_any_element(),
        WidgetItem::Button { label, link } => link_to(
            row(p, eid(path, "button"))
                .child(
                    line(13., p.muted_foreground)
                        .flex_1()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(label.clone()),
                )
                // The arrow ends where the text above it ends.
                .child(icon("alt-arrow-right", 14., p.muted_foreground).mr(px(-4.))),
            link.as_deref(),
            label,
        )
        .into_any_element(),
        WidgetItem::Row { items } => div()
            .flex()
            .gap(px(12.))
            .min_w_0()
            .children(items.iter().enumerate().filter_map(|(index, shown)| {
                let shown = item(p, shown, &format!("{path}-{index}"))?;
                Some(div().flex_1().min_w_0().child(shown))
            }))
            .into_any_element(),
        WidgetItem::Unknown => return None,
    })
}

fn list_item(p: &UiBlockPalette, item: &ListItem, path: &str) -> AnyElement {
    let done = item.done == Some(true);
    let alert = alert(item.tone);
    let text = line(
        14.,
        match (done, &item.detail) {
            (true, _) => p.muted_foreground,
            (false, None) => tint(p, alert, p.foreground),
            (false, Some(_)) => p.foreground,
        },
    )
    .flex_1()
    .truncate()
    .when(done, |text| text.line_through())
    .child(item.text.clone());
    let row = row(p, eid(path, "item"))
        .when_some(item.done, |row, done| {
            row.child(if done {
                icon("check-circle", 16., p.muted_foreground).into_any_element()
            } else {
                div()
                    .flex_none()
                    .size(px(15.))
                    .rounded_full()
                    .border_1()
                    .border_color(p.muted_foreground)
                    .into_any_element()
            })
        })
        .child(text)
        .when_some(item.detail.clone(), |row, detail| {
            row.child(
                line(12., tint(p, alert, p.muted_foreground))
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
