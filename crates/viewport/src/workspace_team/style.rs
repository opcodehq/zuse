//! The Workspace pages' look, on onboarding's tokens ([`look`]): titled
//! sections over one rounded card each, 14px rows with quiet 12px detail,
//! monogram avatars (rounded squares for workspaces, circles for people),
//! role pills, and small ink buttons for the one action a row offers.
use crate::assets::icon;
use crate::onboarding::look;
use crate::palette::tone;
use crate::privacy::SensitiveText;
use crate::settings_style as s;
use gpui::{prelude::*, *};

/// Up to two initials, taken from the first two words (or the first two letters).
pub(super) fn initials(name: &str) -> String {
    let words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == '@' || c == '.' || c == '-' || c == '_')
        .filter(|word| !word.is_empty())
        .collect();
    let mut out = String::new();
    match words.as_slice() {
        [] => out.push('?'),
        [only] => out.extend(only.chars().take(2)),
        [first, second, ..] => {
            out.extend(first.chars().take(1));
            out.extend(second.chars().take(1));
        }
    }
    out.to_uppercase()
}

fn hue(seed: &str) -> f32 {
    // Stable, muted hues that sit beside the app's green accent.
    const HUES: [f32; 6] = [92., 150., 192., 36., 262., 330.];
    let hash = seed
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    HUES[hash as usize % HUES.len()] / 360.
}

fn monogram(seed: &str, label: &str, size: f32) -> Div {
    let h = hue(seed);
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .bg(tone(hsla(h, 0.28, 0.24, 1.), hsla(h, 0.38, 0.88, 1.)))
        .border_1()
        .border_color(tone(hsla(h, 0.3, 0.34, 0.6), hsla(h, 0.3, 0.72, 0.6)))
        .text_color(tone(hsla(h, 0.55, 0.82, 1.), hsla(h, 0.45, 0.28, 1.)))
        .text_size(px((size * 0.4).max(9.)))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initials(label))
}

/// Rounded-square monogram for a workspace.
pub(crate) fn avatar(seed: &str, label: &str, size: f32) -> Div {
    monogram(seed, label, size).rounded(px((size * 0.28).round()))
}

/// Round monogram for a person.
pub(crate) fn person(seed: &str, label: &str, size: f32) -> Div {
    monogram(seed, label, size).rounded_full()
}

/// A dashed-outline circle for someone invited who hasn't joined yet,
/// lettered from their address.
pub(super) fn invited_person(email: &str, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_dashed()
        .border_color(look::muted().opacity(0.6))
        .text_size(px((size * 0.4).max(9.)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::muted())
        .child(email.chars().take(1).collect::<String>().to_uppercase())
}

pub(super) fn role_label(role: &str) -> &'static str {
    match role {
        "owner" => "Owner",
        "admin" => "Admin",
        "developer" => "Developer",
        "billing" => "Billing",
        _ => "Member",
    }
}

pub(super) fn role_description(role: &str) -> &'static str {
    match role {
        "owner" => "Full control, including billing and ownership.",
        "admin" => "Manages members, connections and settings.",
        "developer" => "Runs chats and edits the machine setup and shared secrets.",
        "billing" => "Sees billing and usage. No access to chats.",
        _ => "Creates and runs their own private chats.",
    }
}

/// "Expires in 3 days" / "Expired", from an RFC 3339 time.
pub(super) fn expiry(at: &str) -> Option<String> {
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    let left = at.with_timezone(&chrono::Utc) - chrono::Utc::now();
    Some(if left.num_seconds() <= 0 {
        "Expired".into()
    } else if left.num_hours() < 24 {
        "Expires today".into()
    } else {
        let days = (left.num_hours() + 23) / 24;
        if days == 1 {
            "Expires tomorrow".into()
        } else {
            format!("Expires in {days} days")
        }
    })
}

pub(super) fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// A quiet pill naming a role or state.
pub(super) fn tag(label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .h(px(22.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(s::frame_bg())
        .border_1()
        .border_color(look::hairline())
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::muted())
        .whitespace_nowrap()
        .child(label.into())
}

/// "You", beside your own name.
pub(super) fn you() -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .h(px(18.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .bg(crate::cloud_settings::kit::accent().opacity(0.16))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::text())
        .child("You")
}

/// The number beside a section title ("4 members").
pub(super) fn count_label(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(look::muted())
        .child(text.into())
}

/// A titled section: 15px title with an optional accessory on the right,
/// then its content.
pub(super) fn section(
    title: impl Into<SharedString>,
    accessory: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .min_h(px(28.))
                .child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(look::text())
                        .child(title.into()),
                )
                .when_some(accessory, |row, accessory| row.child(accessory)),
        )
        .child(body)
}

/// A card row: leading mark, title over one line of detail, trailing controls.
pub(super) fn list_row(
    first: bool,
    leading: Option<AnyElement>,
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> Div {
    look::list_row(first, leading, title, description, trailing)
}

/// A row whose title carries a trailing badge ("Ada Lovelace  You").
pub(super) fn titled_row(
    first: bool,
    leading: AnyElement,
    title: impl Into<SharedString>,
    badge: Option<Div>,
    description: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> Div {
    let description: SharedString = description.into();
    div()
        .w_full()
        .min_h(px(60.))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .when(!first, |v| v.border_t_1().border_color(look::hairline()))
        .child(leading)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(1.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look::text())
                                .child(SensitiveText::new(title)),
                        )
                        .when_some(badge, |row, badge| row.child(badge)),
                )
                .when(!description.is_empty(), |v| {
                    v.child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(17.))
                            .text_color(look::muted())
                            .child(SensitiveText::new(description)),
                    )
                }),
        )
        .when_some(trailing, |v, trailing| {
            v.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(trailing),
            )
        })
}

/// A compact ink button for a row's main action ("Join", "Invite people").
pub(super) fn small_primary(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    let label = label.into();
    let fill = look::ink();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(if enabled { 0 } else { -1 })
        .flex_none()
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(7.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::on_ink())
        .map(|v| {
            if enabled {
                v.bg(fill)
                    .cursor_pointer()
                    .hover(move |v| v.bg(fill.opacity(0.86)))
            } else {
                v.bg(fill.opacity(0.4))
            }
        })
        .child(label)
}

/// A primary button with a leading glyph ("+ Invite people").
pub(super) fn primary_with_glyph(
    id: impl Into<ElementId>,
    glyph: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    let mark = icon(glyph).size(px(14.)).text_color(look::on_ink());
    let button = small_primary(id, label, enabled);
    // The glyph sits before the label.
    button.flex_row_reverse().child(mark)
}

/// A borderless text button ("Decline", "Cancel").
pub(super) fn text_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .flex_none()
        .h(px(30.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(7.))
        .cursor_pointer()
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look::muted())
        .hover(|v| v.bg(s::frame_bg()).text_color(look::text()))
        .child(label)
}

/// The raised secondary button ("Switch", "Leave workspace").
pub(super) fn secondary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    look::small_button(id, label)
}

/// A raised button in the destructive colour ("Delete workspace…").
pub(super) fn danger(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    look::small_button(id, label)
        .text_color(s::destructive_text())
        .border_color(s::destructive_text().opacity(0.3))
}

/// A full red button that confirms a destructive dialog.
pub(super) fn danger_fill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    enabled: bool,
) -> Stateful<Div> {
    let label = label.into();
    let fill = s::destructive_text();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(if enabled { 0 } else { -1 })
        .flex_none()
        .h(px(34.))
        .px(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla(0., 0., 1., 1.))
        .map(|v| {
            if enabled {
                v.bg(fill)
                    .cursor_pointer()
                    .hover(move |v| v.bg(fill.opacity(0.88)))
            } else {
                v.bg(fill.opacity(0.4))
            }
        })
        .child(label)
}

/// A one-line banner: a tinted icon and text, with an optional trailing control.
pub(super) fn banner(
    glyph: &'static str,
    color: Hsla,
    text: impl Into<SharedString>,
    trailing: Option<AnyElement>,
) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(14.))
        .py(px(10.))
        .rounded(px(look::RADIUS + 2.))
        .border_1()
        .border_color(color.opacity(0.28))
        .bg(color.opacity(0.07))
        .child(icon(glyph).size(px(15.)).flex_none().text_color(color))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(look::text())
                .child(SensitiveText::new(text)),
        )
        .when_some(trailing, |row, trailing| row.child(trailing))
}

/// A centred empty state inside a card: a mark, a title, one sentence and
/// the action that fills it.
pub(super) fn empty(
    mark: impl IntoElement,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    action: Option<AnyElement>,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .px(px(24.))
        .py(px(28.))
        .gap(px(6.))
        .child(div().pb(px(6.)).child(mark))
        .child(
            div()
                .text_size(px(15.))
                .line_height(px(22.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look::text())
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(380.))
                .text_center()
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(look::muted())
                .child(SensitiveText::new(body)),
        )
        .when_some(action, |v, action| v.child(div().pt(px(10.)).child(action)))
}

/// Three overlapping person circles, for empty member lists.
pub(super) fn people_mark() -> Div {
    let ring = |seed: &str, label: &str| {
        person(seed, label, 34.)
            .border_2()
            .border_color(look::surface())
    };
    div()
        .flex()
        .child(ring("mark-a", "A"))
        .child(div().ml(px(-10.)).child(ring("mark-b", "+")))
        .child(div().ml(px(-10.)).child(ring("mark-c", "B")))
}
