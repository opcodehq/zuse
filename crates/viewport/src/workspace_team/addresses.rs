//! Email addresses typed or pasted into one field, shown as chips. Inviting
//! people and sharing a chat with certain people both use it.
use super::style::person;
use crate::assets::icon;
use crate::onboarding::look;
use crate::privacy::SensitiveText;
use crate::settings_style as s;
use gpui::{prelude::*, *};
use std::rc::Rc;

/// Characters that end an address while typing or pasting.
pub(crate) fn separator(c: char) -> bool {
    matches!(c, ',' | ';' | ' ' | '\n' | '\t' | '<' | '>')
}

/// A plausible email address: one `@`, something before it and a dotted domain.
pub(crate) fn valid_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    email.len() <= 254
        && !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !email.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Moves every finished address in `text` into `chips` and returns what is
/// still being typed. With `all`, the last address counts as finished.
pub(crate) fn absorb(chips: &mut Vec<String>, text: &str, all: bool) -> String {
    let mut parts: Vec<&str> = text.split(separator).collect();
    let rest = if all { "" } else { parts.pop().unwrap_or("") };
    for part in parts {
        let email = part.trim().trim_matches(|c| c == '"' || c == '\'');
        if email.is_empty() || chips.iter().any(|chip| chip.eq_ignore_ascii_case(email)) {
            continue;
        }
        chips.push(email.to_owned());
    }
    rest.to_owned()
}

/// A person circle for an address, lettered from its name part.
pub(crate) fn email_avatar(email: &str, size: f32) -> Div {
    let letter: String = email.chars().take(1).collect();
    person(email, &letter, size)
}

/// The field: chips, then the input, wrapping as it fills. `id` also names
/// the chips' remove buttons.
pub(crate) fn address_field(
    id: &'static str,
    chips: &[String],
    input: impl IntoElement,
    remove: Rc<dyn Fn(usize, &mut App)>,
    focus: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let mut field = div()
        .id(id)
        .w_full()
        .min_h(px(look::CONTROL_HEIGHT))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(look::RADIUS))
        .border_1()
        .border_color(look::hairline())
        .bg(look::surface())
        .cursor_text();
    for (index, chip) in chips.iter().enumerate() {
        let valid = valid_email(chip);
        let remove = remove.clone();
        let color = if valid {
            look::text()
        } else {
            s::destructive_text()
        };
        field = field.child(
            div()
                .flex_none()
                .h(px(26.))
                .pl(px(3.))
                .pr(px(3.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(13.))
                .border_1()
                .border_color(if valid {
                    look::hairline()
                } else {
                    s::destructive_text().opacity(0.4)
                })
                .bg(if valid {
                    s::frame_bg()
                } else {
                    s::destructive_text().opacity(0.08)
                })
                .child(email_avatar(chip, 20.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(color)
                        .child(SensitiveText::new(chip.clone())),
                )
                .child(
                    div()
                        .id((id, index))
                        .role(Role::Button)
                        .aria_label(SharedString::from(format!("Remove {chip}")))
                        .size(px(18.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|v| v.bg(look::hairline()))
                        .child(icon("close").size(px(10.)).text_color(look::muted()))
                        .on_click(move |_, _, cx| {
                            remove(index, cx);
                            cx.stop_propagation();
                        }),
                ),
        );
    }
    field
        .child(div().flex_1().min_w(px(160.)).px(px(4.)).child(input))
        .on_click(move |_, _, cx| focus(cx))
        .into_any_element()
}
