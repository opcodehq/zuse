//! Workspace identity: monogram avatars and role names. Everything else on
//! the Workspace page uses the shared settings kit.
use crate::palette::tone;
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

/// Rounded-square monogram used for workspaces and members.
pub(crate) fn avatar(seed: &str, label: &str, size: f32) -> Div {
    let h = hue(seed);
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px((size * 0.28).round()))
        .bg(tone(hsla(h, 0.28, 0.24, 1.), hsla(h, 0.38, 0.88, 1.)))
        .border_1()
        .border_color(tone(hsla(h, 0.3, 0.34, 0.6), hsla(h, 0.3, 0.72, 0.6)))
        .text_color(tone(hsla(h, 0.55, 0.82, 1.), hsla(h, 0.45, 0.28, 1.)))
        .text_size(px((size * 0.42).max(9.)))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .child(initials(label))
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

// Legacy pieces still used by `models.rs` until its connections move to the
// Cloud computer's Agent accounts page. Do not use them on new surfaces.
use crate::palette::rgb;
use crate::settings_style as s;
use crate::cloud_settings::kit;
use crate::shell::{BORDER, MUTED, TEXT};
#[allow(dead_code)]
pub(super) const ACCENT: u32 = 0x89ca21;

#[allow(dead_code)]
pub(super) fn pill(label: impl Into<SharedString>, accent: bool) -> Div {
    kit::pill(label, if accent { kit::Tone::Ready } else { kit::Tone::Neutral })
}

#[allow(dead_code)]
pub(super) fn contain_activation(event: &KeyDownEvent, _: &mut Window, cx: &mut App) {
    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tone {
    Primary,
}

#[allow(dead_code)]
pub(super) fn action(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    _tone: Tone,
) -> Stateful<Div> {
    primary(id, label)
}
#[allow(dead_code)]
pub(super) fn primary(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    kit::primary_button(id, label, true)
}
#[allow(dead_code)]
pub(super) fn quiet(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    kit::quiet_button(id, label)
}

/// Single-line input frame that follows the active theme.
#[allow(dead_code)]
pub(super) fn field() -> Div {
    div()
        .flex_1()
        .min_w(px(160.))
        .flex()
        .items_center()
        .h(px(s::CONTROL_HEIGHT))
        .px(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(s::card_bg())
        .text_size(px(12.))
}

/// Row inside a settings card: leading content grows, trailing controls stay right.
#[allow(dead_code)]
pub(super) fn row(first: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(s::ROW_PAD_X))
        .py(px(s::ROW_PAD_Y))
        .min_h(px(52.))
        .when(!first, |row| row.border_t_1().border_color(rgb(BORDER)))
}

#[allow(dead_code)]
pub(super) fn stack(title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> Div {
    let subtitle = subtitle.into();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .truncate()
                .text_size(px(12.5))
                .line_height(px(17.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(TEXT))
                .child(title.into()),
        )
        .when(!subtitle.is_empty(), |stack| {
            stack.child(
                div()
                    .truncate()
                    .text_size(px(11.))
                    .line_height(px(15.))
                    .text_color(rgb(MUTED))
                    .child(subtitle),
            )
        })
}

#[allow(dead_code)]
pub(super) fn section(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    action: Option<AnyElement>,
    body: impl IntoElement,
) -> Div {
    kit::section(title, description, action, body)
}

#[allow(dead_code)]
pub(super) fn notice(text: impl Into<SharedString>, destructive: bool) -> Div {
    let color: Hsla = if destructive {
        s::destructive_text()
    } else {
        rgb(MUTED).into()
    };
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .rounded(px(9.))
        .border_1()
        .border_color(color.opacity(0.3))
        .bg(color.opacity(0.06))
        .text_size(px(11.5))
        .line_height(px(16.))
        .text_color(if destructive { color } else { rgb(TEXT).into() })
        .child(
            crate::assets::icon(if destructive {
                "danger-triangle"
            } else {
                "info-circle"
            })
            .size(px(14.))
            .mt(px(1.))
            .text_color(color),
        )
        .child(div().flex_1().min_w_0().child(text.into()))
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[test]
    fn initials_cover_names_and_addresses() {
        assert_eq!(initials("Team workspace"), "TW");
        assert_eq!(initials("acme"), "AC");
        assert_eq!(initials("hana.mori@example.com"), "HM");
        assert_eq!(initials(""), "?");
    }
}
