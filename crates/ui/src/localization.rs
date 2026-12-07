//! Native persistence for the localization context shared with browser-compatible views.
use gpui::{App, Global};
use zuse_i18n::LanguagePreference;

pub use zuse_viewport::localization::{Localization, element, localizer, message, text};

pub struct LanguageSaveError(pub Option<String>);
impl Global for LanguageSaveError {}

pub fn init(preference: LanguagePreference, cx: &mut App) {
    zuse_viewport::localization::configure(preference, zuse_i18n::system_languages(), cx);
    cx.set_global(LanguageSaveError(None));
}
pub fn set(preference: LanguagePreference, cx: &mut App) {
    if crate::settings::set_language(preference, cx).is_err() {
        let error = message(cx, zuse_i18n::messages::common::saveLanguageError);
        cx.set_global(LanguageSaveError(Some(error)));
        cx.refresh_windows();
        return;
    }
    init(preference, cx);
    let menus = crate::app_menus::app_menus(cx);
    cx.set_menus(menus);
    cx.refresh_windows();
}

/// System preferences can change while the application is inactive.
pub fn refresh_system(cx: &mut App) {
    let preference = crate::settings::current(cx).language;
    if preference != LanguagePreference::System {
        return;
    }
    let locale = preference.resolve(&zuse_i18n::system_languages());
    if localizer(cx).locale() == locale {
        return;
    }
    init(preference, cx);
    let menus = crate::app_menus::app_menus(cx);
    cx.set_menus(menus);
    cx.refresh_windows();
}
