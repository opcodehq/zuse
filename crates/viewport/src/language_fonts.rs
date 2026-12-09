//! Offline CJK coverage with regional UI glyphs and a full fallback for user text.
use gpui::{App, FontFallbacks};
use std::borrow::Cow;
use zuse_i18n::Locale;

const FACES: &[&[u8]] = &[
    include_bytes!("../assets/fonts/ZuseCJK-sc.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-tc.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-jp.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-kr.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-Fallback.ttf"),
    include_bytes!("../assets/fonts/ZuseKorean-Fallback.otf"),
];
pub fn faces() -> impl Iterator<Item = &'static [u8]> {
    FACES.iter().copied()
}
pub fn register(cx: &App) {
    cx.text_system()
        .add_fonts(faces().map(Cow::Borrowed).collect())
        .expect("bundled CJK fonts");
}
pub fn fallbacks(locale: Locale) -> FontFallbacks {
    let regional = match locale {
        Locale::ZhHant => "Zuse CJK TC",
        Locale::Ja => "Zuse CJK JP",
        Locale::Ko => "Zuse CJK KR",
        _ => "Zuse CJK SC",
    };
    FontFallbacks::from_fonts(vec![
        regional.into(),
        "Zuse Korean Fallback".into(),
        "Zuse CJK Fallback".into(),
    ])
}
