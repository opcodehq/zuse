//! Turns hiding sensitive text on and off on this computer.
//! [`zuse_viewport::privacy`] says what is hidden and how it looks.
use crate::settings::{self, SavePolicy};
use gpui::App;
use zuse_viewport::privacy;

/// Hides sensitive text or shows it again. The choice outlasts a restart.
pub fn set_hidden(hidden: bool, cx: &mut App) {
    privacy::set_hidden(hidden, cx);
    settings::update(SavePolicy::Immediate, cx, |settings| {
        settings.hide_sensitive_text = hidden;
    });
}

pub fn toggle(cx: &mut App) {
    set_hidden(!privacy::is_hidden(cx), cx);
}
