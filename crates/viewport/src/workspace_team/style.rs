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
