//! The card to share: one SVG, drawn to a PNG on this computer.
//!
//! It takes only a [`Poster`], which has no place for a project, a computer,
//! a path or a price.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, fontdb},
};
use std::{
    fmt::Write as _,
    sync::{Arc, OnceLock},
};
use zuse_i18n::{Locale, Localizer, messages::wrapped as text};
use zuse_protocol::{
    interns::InternAvatar,
    presentation::{
        WEBSITE,
        intern_mascots::{Act, SIDE, draw, resolve, still_pose},
    },
};

const WIDTH: f32 = 1080.;
const HEIGHT: f32 = 1350.;
const MARGIN: f32 = 84.;
const GAP: f32 = 32.;

const GROUND: &str = "#101010";
const INK: &str = "#efefef";
const MUTED: &str = "#b9b9b9";
const ACCENT: &str = "#e6f451";

const REGULAR: &[u8] = include_bytes!("../../ui/assets/fonts/Geist.ttf");
const MEDIUM: &[u8] = include_bytes!("../../ui/assets/fonts/Geist-Medium.ttf");
const MARK: &str = include_str!("../../ui/assets/icons/zuse-logo.svg");

/// Everything the picture shows.
pub struct Poster {
    pub title: String,
    /// A number and what it counts.
    pub hero: (String, String),
    pub facts: Vec<(String, String)>,
    pub model: Option<(String, String)>,
    /// Turns by week.
    pub weeks: Vec<u32>,
    pub interns: Vec<InternAvatar>,
}

impl Poster {
    /// For people who cannot see it.
    pub fn in_words(&self) -> String {
        let facts = std::iter::once(&self.hero).chain(&self.facts);
        let mut words = vec![self.title.clone()];
        words.extend(facts.map(|(number, label)| format!("{number} {label}")));
        words.extend(
            self.model
                .iter()
                .map(|(label, name)| format!("{label}: {name}")),
        );
        words.join(". ")
    }
}

/// The picture as a base64 PNG, or nothing if it cannot be drawn.
pub fn png(poster: &Poster, locale: Locale) -> Option<String> {
    let fonts = fonts(locale);
    let options = usvg::Options {
        font_family: "Geist".into(),
        fontdb: fonts,
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(&svg(poster, locale), &options).ok()?;
    let mut pixels = Pixmap::new(WIDTH as u32, HEIGHT as u32)?;
    resvg::render(&tree, Transform::identity(), &mut pixels.as_mut());
    Some(STANDARD.encode(pixels.encode_png().ok()?))
}

/// Whether this computer has the letters for a picture in `locale`. Geist
/// covers the Latin ones; the rest come from the system, which may lack them.
pub fn can_write(locale: Locale) -> bool {
    let sample = text::share_streak(&Localizer::new(locale));
    let fonts = fonts(locale);
    let known = |letter: char| {
        letter.is_ascii()
            || fonts.faces().any(|face| {
                fonts
                    .with_face_data(face.id, |data, index| {
                        let face = ttf_parser::Face::parse(data, index).ok()?;
                        face.glyph_index(letter)
                    })
                    .flatten()
                    .is_some()
            })
    };
    sample.chars().all(known)
}

fn is_latin(locale: Locale) -> bool {
    matches!(locale, Locale::En | Locale::Fr | Locale::De)
}

fn fonts(locale: Locale) -> Arc<fontdb::Database> {
    static LATIN: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    static ALL: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    let load = |system: bool| {
        let mut fonts = fontdb::Database::new();
        fonts.load_font_data(REGULAR.to_vec());
        fonts.load_font_data(MEDIUM.to_vec());
        if system {
            fonts.load_system_fonts();
        }
        Arc::new(fonts)
    };
    if is_latin(locale) {
        LATIN.get_or_init(|| load(false)).clone()
    } else {
        ALL.get_or_init(|| load(true)).clone()
    }
}

/// Geist first, then the fonts that draw this language's own letter forms.
fn families(locale: Locale) -> &'static str {
    match locale {
        Locale::En | Locale::Fr | Locale::De => "Geist",
        Locale::ZhHans => "Geist, PingFang SC, Microsoft YaHei, Noto Sans CJK SC, Noto Sans SC",
        Locale::ZhHant => "Geist, PingFang TC, Microsoft JhengHei, Noto Sans CJK TC, Noto Sans TC",
        Locale::Ja => "Geist, Hiragino Sans, Yu Gothic, Noto Sans CJK JP, Noto Sans JP",
        Locale::Ko => "Geist, Apple SD Gothic Neo, Malgun Gothic, Noto Sans CJK KR, Noto Sans KR",
    }
}

fn svg(poster: &Poster, locale: Locale) -> String {
    let mut page = Page {
        svg: format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="{}"><rect width="{WIDTH}" height="{HEIGHT}" fill="{GROUND}"/>"#,
            families(locale)
        ),
    };
    page.mark(MARGIN, 76., 48.);
    page.text(Line {
        text: &poster.title,
        at: (MARGIN + 64., 114.),
        size: 38.,
        color: INK,
        width: 600.,
        medium: true,
    });
    let website = WEBSITE.trim_start_matches("https://www.");
    page.text(Line {
        text: website,
        at: (WIDTH - MARGIN - advance(website, 30.), 114.),
        size: 30.,
        color: MUTED,
        width: 200.,
        medium: true,
    });

    let (number, label) = &poster.hero;
    let across = WIDTH - 2. * MARGIN;
    page.text(Line {
        text: number,
        at: (MARGIN - 8., 404.),
        size: 288.,
        color: ACCENT,
        width: across,
        medium: true,
    });
    page.text(Line {
        text: label,
        at: (MARGIN, 478.),
        size: 48.,
        color: INK,
        width: across,
        medium: false,
    });

    let model = poster.model.as_ref().map(|(label, name)| (name, label));
    let cells = poster.facts.iter().map(|(number, label)| (number, label));
    let width = (across - GAP) / 2.;
    for (index, (value, label)) in cells.chain(model).take(4).enumerate() {
        let x = MARGIN + (index % 2) as f32 * (width + GAP);
        let y = 636. + (index / 2) as f32 * 160.;
        page.text(Line {
            text: value,
            at: (x, y),
            size: 64.,
            color: INK,
            width,
            medium: true,
        });
        page.text(Line {
            text: label,
            at: (x, y + 46.),
            size: 30.,
            color: MUTED,
            width,
            medium: false,
        });
    }
    page.skyline(&poster.weeks);
    page.interns(&poster.interns);
    page.svg + "</svg>"
}

struct Line<'a> {
    text: &'a str,
    /// The start of its baseline.
    at: (f32, f32),
    size: f32,
    color: &'a str,
    /// Longer text is set smaller to stay within this.
    width: f32,
    medium: bool,
}

struct Page {
    svg: String,
}

impl Page {
    fn put(&mut self, part: std::fmt::Arguments) {
        let _ = self.svg.write_fmt(part);
    }

    fn text(&mut self, line: Line) {
        let text = plain(line.text);
        let size = line.size * (line.width / advance(&text, line.size)).min(1.);
        // Large type is set tighter, as on the website.
        let spacing = if line.size > 100. {
            -0.05
        } else if line.size > 40. {
            -0.03
        } else {
            0.
        };
        let weight = if line.medium { 500 } else { 400 };
        self.put(format_args!(
            r#"<text x="{}" y="{}" font-size="{size}" font-weight="{weight}" letter-spacing="{}" fill="{}">{}</text>"#,
            line.at.0,
            line.at.1,
            size * spacing,
            line.color,
            escape(&text),
        ));
    }

    fn mark(&mut self, x: f32, y: f32, side: f32) {
        let start = MARK.find("<path").unwrap_or_default();
        let end = MARK.rfind("</svg>").unwrap_or(MARK.len());
        let path = MARK[start..end].replace("currentColor", ACCENT);
        self.put(format_args!(
            r#"<svg x="{x}" y="{y}" width="{side}" height="{side}" viewBox="390 386 484 484">{path}</svg>"#
        ));
    }

    /// The year week by week, dithered like the charts in the app: solid at
    /// the ground, thinning out towards the value.
    fn skyline(&mut self, weeks: &[u32]) {
        const CELL: f32 = 6.;
        const ROWS: usize = 46;
        const COLUMN: usize = 3;
        let most = weeks.iter().copied().max().unwrap_or(0).max(1);
        let step = WIDTH / 53.;
        let mut path = String::new();
        for (week, turns) in weeks.iter().enumerate() {
            let lit = (*turns as usize * ROWS).div_ceil(most as usize);
            for row in 0..lit {
                for column in 0..COLUMN {
                    let depth = 1. - row as f32 / lit as f32;
                    let x = week * (COLUMN + 1) + column;
                    if row + 1 < lit && 0.3 + 0.7 * depth <= threshold(x, row) {
                        continue;
                    }
                    let left = week as f32 * step + column as f32 * CELL + 1.;
                    let top = HEIGHT - (row + 1) as f32 * CELL;
                    let _ = write!(path, "M{left:.1} {top}h5v5h-5z");
                }
            }
        }
        self.put(format_args!(r#"<path d="{path}" fill="{ACCENT}"/>"#));
    }

    /// Standing at the bottom edge, in front of their work.
    fn interns(&mut self, interns: &[InternAvatar]) {
        const SIZE: f32 = 190.;
        let scale = SIZE / SIDE as f32;
        for (index, avatar) in interns.iter().enumerate() {
            let (mascot, color) = resolve(avatar);
            let x = WIDTH - MARGIN - SIZE / 2. - index as f32 * SIZE * 0.86;
            let y = HEIGHT - SIZE * 0.42;
            self.put(format_args!(
                r#"<g transform="translate({x} {y}) scale({scale})">"#
            ));
            for layer in draw(&still_pose(mascot, Act::Idle), color.body) {
                self.put(format_args!(
                    r##"<path d="{}" fill="#{:06x}" fill-opacity="{}"/>"##,
                    layer.svg(),
                    layer.color,
                    layer.alpha,
                ));
            }
            self.svg.push_str("</g>");
        }
    }
}

/// One step of the ordered dither the app's charts use.
fn threshold(x: usize, y: usize) -> f32 {
    const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    (f32::from(BAYER[y % 4][x % 4]) + 0.5) / 16.
}

/// Without the invisible direction marks messages put around their values.
fn plain(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// How wide `text` is at `size`. Letters Geist lacks are taken as square.
fn advance(text: &str, size: f32) -> f32 {
    static FACE: OnceLock<Option<ttf_parser::Face<'static>>> = OnceLock::new();
    let Some(face) = FACE.get_or_init(|| ttf_parser::Face::parse(MEDIUM, 0).ok()) else {
        return 0.;
    };
    let em = f32::from(face.units_per_em());
    let width = |letter| {
        face.glyph_index(letter)
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            .map_or(1., |units| f32::from(units) / em)
    };
    text.chars().map(width).sum::<f32>() * size
}
