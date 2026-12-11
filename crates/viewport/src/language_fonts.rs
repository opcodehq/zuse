//! Offline CJK coverage on native platforms and lazy URL manifest for Web builds.
use gpui::{App, FontFallbacks};
use zuse_i18n::Locale;

pub const FONT_ASSET_FILENAMES: &[&str] = &[
    "ZuseCJK-sc.otf",
    "ZuseCJK-tc.otf",
    "ZuseCJK-jp.otf",
    "ZuseCJK-kr.otf",
    "ZuseCJK-Fallback.ttf",
    "ZuseKorean-Fallback.otf",
];

#[cfg(not(target_arch = "wasm32"))]
const FACES: &[&[u8]] = &[
    include_bytes!("../assets/fonts/ZuseCJK-sc.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-tc.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-jp.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-kr.otf"),
    include_bytes!("../assets/fonts/ZuseCJK-Fallback.ttf"),
    include_bytes!("../assets/fonts/ZuseKorean-Fallback.otf"),
];

/// Faces the browser build has downloaded so far, in load order. The list only
/// grows, so callers that mirror it (the SVG font database) can append the tail.
#[cfg(target_arch = "wasm32")]
static DOWNLOADED: std::sync::Mutex<Vec<&'static [u8]>> = std::sync::Mutex::new(Vec::new());

/// CJK faces available to this build: every bundled face on native, and the
/// faces downloaded so far on the web.
pub fn faces() -> impl Iterator<Item = &'static [u8]> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        FACES.iter().copied()
    }
    #[cfg(target_arch = "wasm32")]
    {
        DOWNLOADED
            .lock()
            .map(|faces| faces.clone())
            .unwrap_or_default()
            .into_iter()
    }
}

/// Lists a downloaded face, once GPUI has installed it, so `faces()` and with
/// it SVG text outlining can use it for the rest of the session.
#[cfg(target_arch = "wasm32")]
pub fn keep_downloaded(face: &'static [u8]) {
    if let Ok(mut faces) = DOWNLOADED.lock() {
        faces.push(face);
    }
}

pub fn register(cx: &App) {
    #[cfg(not(target_arch = "wasm32"))]
    cx.text_system()
        .add_fonts(faces().map(std::borrow::Cow::Borrowed).collect())
        .expect("bundled CJK fonts");
    #[cfg(target_arch = "wasm32")]
    let _ = cx;
}

/// Returns whether `locale` is a CJK UI locale requiring bundled CJK faces.
pub fn is_cjk_locale(locale: Locale) -> bool {
    matches!(
        locale,
        Locale::ZhHans | Locale::ZhHant | Locale::Ja | Locale::Ko
    )
}

/// Returns whether any browser `navigator.languages` tag prefers Chinese, Japanese, or Korean.
pub fn has_cjk_language_tag(languages: &[String]) -> bool {
    languages.iter().any(|tag| {
        let lower = tag.trim().to_ascii_lowercase();
        matches!(lower.as_str(), "zh" | "ja" | "ko")
            || lower.starts_with("zh-")
            || lower.starts_with("zh_")
            || lower.starts_with("ja-")
            || lower.starts_with("ja_")
            || lower.starts_with("ko-")
            || lower.starts_with("ko_")
    })
}

/// Returns true if `text` contains any CJK, Kana, or Hangul codepoints.
pub fn contains_cjk_script(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch,
            '\u{1100}'..='\u{11FF}'
                | '\u{2E80}'..='\u{2FFF}'
                | '\u{3000}'..='\u{9FFF}'
                | '\u{A960}'..='\u{A97F}'
                | '\u{AC00}'..='\u{D7FF}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{FE30}'..='\u{FE4F}'
                | '\u{FF00}'..='\u{FFEF}'
                | '\u{20000}'..='\u{2FA1F}'
        )
    })
}

/// Validates SFNT/OpenType/TrueType magic bytes so SPA HTML fallbacks are never fed to `add_fonts`.
pub fn is_valid_sfnt_font(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && matches!(
            &bytes[..4],
            b"OTTO" | [0x00, 0x01, 0x00, 0x00] | b"true" | b"ttcf"
        )
}

/// Resolves a copied static asset path against either `/app/` (hosted browser) or `/`.
pub fn resolve_asset_url(pathname: &str, relative: &str) -> String {
    let relative = relative.trim_start_matches('/');
    if pathname == "/app" || pathname.starts_with("/app/") {
        format!("/app/{relative}")
    } else {
        format!("/{relative}")
    }
}

/// Ordered asset URLs for lazy-loading CJK fonts in browser builds.
/// Loads the regional UI face first, followed by Korean and pan-CJK fallbacks.
pub fn asset_urls_for_locale(locale: Locale) -> Vec<&'static str> {
    let regional = match locale {
        Locale::ZhHant => "fonts/languages/ZuseCJK-tc.otf",
        Locale::Ja => "fonts/languages/ZuseCJK-jp.otf",
        Locale::Ko => "fonts/languages/ZuseCJK-kr.otf",
        _ => "fonts/languages/ZuseCJK-sc.otf",
    };
    vec![
        regional,
        "fonts/languages/ZuseKorean-Fallback.otf",
        "fonts/languages/ZuseCJK-Fallback.ttf",
    ]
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn locale_urls_prioritize_regional_font_and_assets_exist_on_disk() {
        assert_eq!(
            asset_urls_for_locale(Locale::ZhHant)[0],
            "fonts/languages/ZuseCJK-tc.otf"
        );
        assert_eq!(
            asset_urls_for_locale(Locale::Ja)[0],
            "fonts/languages/ZuseCJK-jp.otf"
        );
        assert_eq!(
            asset_urls_for_locale(Locale::Ko)[0],
            "fonts/languages/ZuseCJK-kr.otf"
        );
        assert_eq!(
            asset_urls_for_locale(Locale::ZhHans)[0],
            "fonts/languages/ZuseCJK-sc.otf"
        );
        assert_eq!(
            asset_urls_for_locale(Locale::En)[0],
            "fonts/languages/ZuseCJK-sc.otf"
        );

        let fonts_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts");
        let mut total_bytes = 0usize;
        for name in FONT_ASSET_FILENAMES {
            let bytes = std::fs::read(fonts_dir.join(name))
                .unwrap_or_else(|e| panic!("missing font asset {name}: {e}"));
            assert!(!bytes.is_empty());
            assert!(
                is_valid_sfnt_font(&bytes),
                "{name} must have valid SFNT magic"
            );
            total_bytes += bytes.len();
        }
        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(FACES.iter().map(|f| f.len()).sum::<usize>(), total_bytes);
        println!(
            "MEASURED_PR8_FONTS count={} raw_bytes={}",
            FONT_ASSET_FILENAMES.len(),
            total_bytes
        );
        assert!(total_bytes > 9_000_000);
    }

    #[test]
    fn lazy_font_triggers_and_url_resolution_handle_edge_cases() {
        assert!(is_cjk_locale(Locale::ZhHans));
        assert!(is_cjk_locale(Locale::ZhHant));
        assert!(is_cjk_locale(Locale::Ja));
        assert!(is_cjk_locale(Locale::Ko));
        assert!(!is_cjk_locale(Locale::En));
        assert!(!is_cjk_locale(Locale::Fr));
        assert!(!is_cjk_locale(Locale::De));

        assert!(has_cjk_language_tag(&["en-US".into(), "ja-JP".into()]));
        assert!(has_cjk_language_tag(&["zh_Hant_TW".into()]));
        assert!(has_cjk_language_tag(&["ko".into()]));
        assert!(!has_cjk_language_tag(&["en-US".into(), "fr-FR".into()]));

        assert!(contains_cjk_script("hello 中文"));
        assert!(contains_cjk_script("日本語テスト"));
        assert!(contains_cjk_script("한국어"));
        assert!(!contains_cjk_script("Plain ASCII & café résumé — 100%"));

        assert!(!is_valid_sfnt_font(b"<!doctype html><html></html>"));
        assert!(!is_valid_sfnt_font(b"OTTO"));
        assert!(is_valid_sfnt_font(b"OTTO\x00\x01\x00\x00\x00\x00\x00\x00"));
        assert!(is_valid_sfnt_font(&[
            0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0
        ]));

        assert_eq!(
            resolve_asset_url("/", "fonts/languages/ZuseCJK-sc.otf"),
            "/fonts/languages/ZuseCJK-sc.otf"
        );
        assert_eq!(
            resolve_asset_url("/chats/123", "/fonts/languages/ZuseCJK-sc.otf"),
            "/fonts/languages/ZuseCJK-sc.otf"
        );
        assert_eq!(
            resolve_asset_url("/app", "fonts/languages/ZuseCJK-jp.otf"),
            "/app/fonts/languages/ZuseCJK-jp.otf"
        );
        assert_eq!(
            resolve_asset_url("/app/chats/123", "fonts/languages/ZuseCJK-kr.otf"),
            "/app/fonts/languages/ZuseCJK-kr.otf"
        );
    }
}
