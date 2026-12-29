//! Which font draws which letters of a line.
//!
//! Geist draws all it can. The drawing library would leave the rest to the
//! first font that has the first missing letter, and to boxes where that font
//! lacks the others. So the fonts are picked here, and a letter that no font
//! has is left out.
use resvg::usvg::fontdb::{Database, FaceInfo, Family, Query, Style, Weight};
use rustybuzz::{Face, UnicodeBuffer, ttf_parser};
use std::{
    ops::Range,
    sync::{Arc, OnceLock},
};
use zuse_i18n::Locale;

const REGULAR: &[u8] = include_bytes!("../../ui/assets/fonts/Geist.ttf");
const MEDIUM: &[u8] = include_bytes!("../../ui/assets/fonts/Geist-Medium.ttf");
const MONO: &[u8] = include_bytes!("../../ui/assets/fonts/GeistMono-Medium.ttf");

/// The app's own fonts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Own {
    Geist,
    Mono,
}

impl Own {
    pub fn name(self) -> &'static str {
        match self {
            Self::Geist => "Geist",
            Self::Mono => "Geist Mono",
        }
    }

    fn face(self) -> &'static Face<'static> {
        static GEIST: OnceLock<Face<'static>> = OnceLock::new();
        static MONO_FACE: OnceLock<Face<'static>> = OnceLock::new();
        let (face, data) = match self {
            Self::Geist => (&GEIST, MEDIUM),
            Self::Mono => (&MONO_FACE, MONO),
        };
        face.get_or_init(|| Face::from_slice(data, 0).expect("Geist is a font"))
    }
}

/// Letters in a row that one font draws.
#[derive(Debug)]
pub struct Run {
    /// `None` for the app's own font.
    pub family: Option<String>,
    pub text: String,
    /// In ems, once its letters are joined.
    pub width: f32,
}

/// `text`, font by font, with all that `font` has in it.
pub fn runs(text: &str, font: Own, locale: Locale) -> Vec<Run> {
    let face = font.face();
    let own = |letter: char| face.glyph_index(letter).is_some() && !unseen(letter);
    let foreign = |letter: char| face.glyph_index(letter).is_none() && !unseen(letter);
    let mut runs = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let drawn = if foreign(first) {
            // The space that follows is the app's: an emoji font has a wide one.
            let end = rest.find(own).unwrap_or(rest.len());
            pick(&database(true), rest[..end].trim_end(), locale)
        } else {
            set(
                face,
                None,
                &rest[..rest.find(foreign).unwrap_or(rest.len())],
            )
        };
        let length: usize = drawn.iter().map(|run| run.text.len()).sum();
        rest = &rest[length.max(first.len_utf8())..];
        runs.extend(drawn);
    }
    runs
}

/// Whether this computer has the letters of `text`.
pub fn can_write(text: &str, locale: Locale) -> bool {
    let runs = runs(text, Own::Geist, locale);
    let written: usize = runs.iter().map(|run| run.text.len()).sum();
    written == text.len()
}

/// The app's own fonts, with `all` the computer's own fonts as well, which take a moment to
/// find.
pub fn database(all: bool) -> Arc<Database> {
    static OWN: OnceLock<Arc<Database>> = OnceLock::new();
    static ALL: OnceLock<Arc<Database>> = OnceLock::new();
    let load = || {
        let mut fonts = Database::new();
        for font in [REGULAR, MEDIUM, MONO] {
            fonts.load_font_data(font.to_vec());
        }
        if all {
            fonts.load_system_fonts();
        }
        Arc::new(fonts)
    };
    if all { &ALL } else { &OWN }.get_or_init(load).clone()
}

/// The font that gets furthest in `text`, with what it can draw. The first of
/// several: those that go well with the language, then any without serifs.
fn pick(fonts: &Database, text: &str, locale: Locale) -> Vec<Run> {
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
    let drawn = best.and_then(|(face, length)| {
        let (family, text) = (name(face), &text[..length]);
        fonts.with_face_data(of_family(family)?.id, |data, index| {
            Some(set(&Face::from_slice(data, index)?, Some(family), text))
        })?
    });
    drawn.unwrap_or_default()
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

/// `text` in one font, with its letters joined.
fn set(face: &Face, family: Option<&str>, text: &str) -> Vec<Run> {
    let mut letters = UnicodeBuffer::new();
    letters.push_str(text);
    let set = rustybuzz::shape(face, &[], letters);
    let ems = |units: i32| units as f32 / face.units_per_em() as f32;
    let glyphs = set.glyph_infos().iter().zip(set.glyph_positions());
    let glyphs = glyphs.map(|(glyph, at)| (glyph.cluster as usize, ems(at.x_advance)));
    let pieces = pieces(glyphs, text.len()).into_iter();
    pieces
        .map(|(part, width)| Run {
            family: family.map(Into::into),
            text: text[part].into(),
            width,
        })
        .collect()
}

/// How to cut a text of `length` bytes, and how wide each part is. `glyphs`
/// says where the syllable of each one starts in the text, and its width.
///
/// The drawing library takes a syllable to be as wide as its widest glyph, and
/// would put the next one on top of the others. So where a syllable has
/// several, as in Hindi, each is a part of its own.
fn pieces(glyphs: impl Iterator<Item = (usize, f32)>, length: usize) -> Vec<(Range<usize>, f32)> {
    let mut syllables: Vec<(usize, f32)> = Vec::new();
    let mut crowded = false;
    for (start, width) in glyphs {
        match syllables.last_mut() {
            Some(last) if last.0 == start => {
                crowded |= last.1 > 0. && width > 0.;
                last.1 += width;
            }
            _ => syllables.push((start, width)),
        }
    }
    // Text that runs to the left is one piece: its parts would switch places.
    if !crowded || !syllables.is_sorted_by_key(|syllable| syllable.0) {
        let width = syllables.iter().map(|syllable| syllable.1).sum();
        return vec![(0..length, width)];
    }
    let ends = syllables.iter().skip(1).map(|next| next.0).chain([length]);
    let parts = syllables.iter().zip(ends);
    parts
        .map(|(&(start, width), end)| (start..end, width))
        .collect()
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
            let run = pick(&fonts, text, Locale::En).pop()?;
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
        let one = runs("Scout 9", Own::Mono, Locale::Ja);
        assert_eq!((one.len(), &one[0].family), (1, &None));
        let mixed = runs("Scout 漢 9", Own::Geist, Locale::En);
        let (first, last) = (&mixed[0], &mixed[mixed.len() - 1]);
        assert_eq!((first.text.as_str(), &first.family), ("Scout ", &None));
        assert_eq!((last.text.trim(), &last.family), ("9", &None));
        assert!(can_write("Scout 9", Locale::En));
        // A letter that belongs to nobody.
        assert!(!can_write("Scout \u{e8ff0}", Locale::En));
    }

    #[test]
    fn a_crowded_syllable_gets_its_whole_width() {
        let cut = |glyphs: &[(usize, f32)]| pieces(glyphs.iter().copied(), 9);
        // One glyph each, the second with a mark above it.
        let plain = [(0, 0.5), (3, 0.5), (3, 0.), (6, 0.5)];
        assert_eq!(cut(&plain), [(0..9, 1.5)]);
        let crowded = [(0, 0.25), (0, 0.5), (6, 0.5)];
        assert_eq!(cut(&crowded), [(0..6, 0.75), (6..9, 0.5)]);
        let to_the_left = [(6, 0.5), (0, 0.25), (0, 0.5)];
        assert_eq!(cut(&to_the_left), [(0..9, 1.25)]);
    }
}
