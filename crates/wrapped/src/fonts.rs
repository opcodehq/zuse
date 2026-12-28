//! Which font draws which letters of a line.
//!
//! Geist draws all it can. The drawing library would leave the rest to the
//! first font that has the first missing letter, and to boxes where that font
//! lacks the others. So the fonts are picked here, and a letter that no font
//! has is left out.
use resvg::usvg::fontdb::{Database, FaceInfo, Family, ID, Query, Style, Weight};
use rustybuzz::{Face, UnicodeBuffer, ttf_parser};
use std::sync::{Arc, OnceLock};
use zuse_i18n::Locale;

const REGULAR: &[u8] = include_bytes!("../../ui/assets/fonts/Geist.ttf");
const MEDIUM: &[u8] = include_bytes!("../../ui/assets/fonts/Geist-Medium.ttf");

/// Letters in a row that one font draws.
#[derive(Debug)]
pub struct Run {
    /// `None` for Geist.
    pub family: Option<String>,
    pub text: String,
    /// In ems, once its letters are joined.
    pub width: f32,
}

/// `text`, font by font.
pub fn runs(text: &str, locale: Locale) -> Vec<Run> {
    static GEIST: OnceLock<Face<'static>> = OnceLock::new();
    let geist = GEIST.get_or_init(|| Face::from_slice(MEDIUM, 0).expect("Geist is a font"));
    let own = |letter: char| geist.glyph_index(letter).is_some() && !unseen(letter);
    let foreign = |letter: char| geist.glyph_index(letter).is_none() && !unseen(letter);
    let mut runs = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let run = if foreign(first) {
            // The space that follows is Geist's: an emoji font has a wide one.
            let end = rest.find(own).unwrap_or(rest.len());
            pick(&database(true), rest[..end].trim_end(), locale)
        } else {
            let text = &rest[..rest.find(foreign).unwrap_or(rest.len())];
            Some(Run {
                family: None,
                text: text.into(),
                width: across(geist, text),
            })
        };
        rest = &rest[run.as_ref().map_or(first.len_utf8(), |run| run.text.len())..];
        runs.extend(run);
    }
    runs
}

/// Whether this computer has the letters of `text`.
pub fn can_write(text: &str, locale: Locale) -> bool {
    let written: usize = runs(text, locale).iter().map(|run| run.text.len()).sum();
    written == text.len()
}

/// Geist, with `all` the computer's own fonts as well, which take a moment to
/// find.
pub fn database(all: bool) -> Arc<Database> {
    static GEIST: OnceLock<Arc<Database>> = OnceLock::new();
    static ALL: OnceLock<Arc<Database>> = OnceLock::new();
    let load = || {
        let mut fonts = Database::new();
        fonts.load_font_data(REGULAR.to_vec());
        fonts.load_font_data(MEDIUM.to_vec());
        if all {
            fonts.load_system_fonts();
        }
        Arc::new(fonts)
    };
    if all { &ALL } else { &GEIST }.get_or_init(load).clone()
}

/// The font that gets furthest in `text`, with what it can draw. The first of
/// several: those that go well with the language, then any without serifs.
fn pick(fonts: &Database, text: &str, locale: Locale) -> Option<Run> {
    let of_family = |family: &str| {
        let query = Query {
            families: &[Family::Name(family)],
            weight: Weight::MEDIUM,
            ..Query::default()
        };
        fonts.face(fonts.query(&query)?)
    };
    let others = |sans: bool| {
        let fitting = move |face: &&FaceInfo| name(face).contains("Sans") == sans;
        fonts.faces().filter(|face| usable(face)).filter(fitting)
    };
    let known = families(locale).filter_map(of_family);
    let mut best: Option<(&FaceInfo, usize)> = None;
    for candidate in known.chain(others(true)).chain(others(false)) {
        let length = fonts.with_face_data(candidate.id, |data, index| {
            let face = ttf_parser::Face::parse(data, index).ok()?;
            let lacks = |letter| !unseen(letter) && face.glyph_index(letter).is_none();
            Some(text.find(lacks).unwrap_or(text.len()))
        });
        let length = length.flatten().unwrap_or_default();
        if length > best.map_or(0, |(_, furthest)| furthest) {
            best = Some((candidate, length));
        }
        if length == text.len() {
            break;
        }
    }
    let (face, length) = best?;
    let (family, text) = (name(face), &text[..length]);
    let width = fonts.with_face_data(of_family(family)?.id, |data, index| {
        Some(across(&Face::from_slice(data, index)?, text))
    });
    Some(Run {
        family: Some(family.into()),
        text: text.into(),
        width: width.flatten()?,
    })
}

/// Fonts that look well next to Geist: the plain ones of every system, those
/// with the language's own letter forms, its neighbours', then emoji.
fn families(locale: Locale) -> impl Iterator<Item = &'static str> {
    const PLAIN: &[&str] = &[
        "Helvetica Neue",
        "Segoe UI",
        "Noto Sans",
        "DejaVu Sans",
        "Arial",
    ];
    const HANS: &[&str] = &[
        "PingFang SC",
        "Microsoft YaHei",
        "Noto Sans CJK SC",
        "Noto Sans SC",
    ];
    const HANT: &[&str] = &[
        "PingFang TC",
        "Microsoft JhengHei",
        "Noto Sans CJK TC",
        "Noto Sans TC",
    ];
    const JA: &[&str] = &[
        "Hiragino Sans",
        "Yu Gothic",
        "Noto Sans CJK JP",
        "Noto Sans JP",
    ];
    const KO: &[&str] = &[
        "Apple SD Gothic Neo",
        "Malgun Gothic",
        "Noto Sans CJK KR",
        "Noto Sans KR",
    ];
    const EMOJI: &[&str] = &["Apple Color Emoji", "Segoe UI Emoji", "Noto Color Emoji"];
    let own = match locale {
        Locale::En | Locale::Fr | Locale::De | Locale::ZhHans => HANS,
        Locale::ZhHant => HANT,
        Locale::Ja => JA,
        Locale::Ko => KO,
    };
    let all = [PLAIN, own, HANS, HANT, JA, KO, EMOJI];
    all.into_iter().flatten().copied()
}

fn name(face: &FaceInfo) -> &str {
    face.families.first().map_or("", |(name, _)| name)
}

/// Upright, with a name that can be asked for. The last resort of macOS has a
/// box for every letter there is.
fn usable(face: &FaceInfo) -> bool {
    let name = name(face);
    face.style == Style::Normal && !name.contains(['\'', '"']) && !name.contains("LastResort")
}

/// Spaces, joiners and variation selectors, which nobody misses in a font.
fn unseen(letter: char) -> bool {
    let joins = matches!(letter, '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}');
    joins || letter.is_whitespace()
}

/// How wide `text` is, in ems, once its letters are joined.
fn across(face: &Face, text: &str) -> f32 {
    let mut letters = UnicodeBuffer::new();
    letters.push_str(text);
    let set = rustybuzz::shape(face, &[], letters);
    let advances = set.glyph_positions().iter().map(|glyph| glyph.x_advance);
    advances.sum::<i32>() as f32 / face.units_per_em() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_that_gets_furthest_draws_the_most() {
        let mut fonts = Database::new();
        for font in [
            MEDIUM,
            include_bytes!("../../ui/assets/fonts/IBMPlexSans-Regular.ttf"),
            include_bytes!("../../ui/assets/fonts/Lilex-Regular.ttf"),
        ] {
            fonts.load_font_data(font.to_vec());
        }
        let picked = |text| {
            let run = pick(&fonts, text, Locale::En)?;
            assert!(run.width > 0.5, "{run:?}");
            Some((run.family?, run.text))
        };
        let from = |family: &str, text: &str| Some((family.to_owned(), text.to_owned()));
        // Both have Greek letters, only the second one has lines.
        assert_eq!(picked("αβ γ"), from("IBM Plex Sans", "αβ γ"));
        assert_eq!(picked("αβ─γ"), from("Lilex", "αβ─γ"));
        assert_eq!(picked("αβ─漢"), from("Lilex", "αβ─"));
        assert_eq!(picked("漢"), None);
    }

    #[test]
    fn geist_draws_what_it_has_on_every_computer() {
        let one = runs("Scout 9", Locale::Ja);
        assert_eq!((one.len(), &one[0].family), (1, &None));
        let mixed = runs("Scout 漢 9", Locale::En);
        let (first, last) = (&mixed[0], &mixed[mixed.len() - 1]);
        assert_eq!((first.text.as_str(), &first.family), ("Scout ", &None));
        assert_eq!((last.text.trim(), &last.family), ("9", &None));
        assert!(can_write("Scout 9", Locale::En));
        // A letter that belongs to nobody.
        assert!(!can_write("Scout \u{e8ff0}", Locale::En));
    }
}
