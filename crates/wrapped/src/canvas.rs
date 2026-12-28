//! One poster: an SVG put together shape by shape, then drawn to a PNG on
//! this computer.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, fontdb},
};
use std::{
    fmt::Write as _,
    sync::{Arc, OnceLock},
};
use zuse_i18n::Locale;
use zuse_protocol::{
    interns::{InternAvatar, avatar_image_ok},
    presentation::{
        WEBSITE,
        intern_mascots::{Act, SIDE, draw, resolve, still_pose},
    },
    wrapped::InternFace,
};

pub const WIDTH: f32 = 1080.;
pub const HEIGHT: f32 = 1350.;
pub const MARGIN: f32 = 72.;
/// The smallest type anyone reads on a phone.
const SMALLEST: f32 = 24.;
/// Between the margins.
pub const ACROSS: f32 = WIDTH - 2. * MARGIN;

/// `0xrrggbb`.
pub type Color = u32;

const REGULAR: &[u8] = include_bytes!("../../ui/assets/fonts/Geist.ttf");
const MEDIUM: &[u8] = include_bytes!("../../ui/assets/fonts/Geist-Medium.ttf");
const MARK: &str = include_str!("../../ui/assets/icons/zuse-logo.svg");

#[derive(Clone, Copy)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

pub fn area(x: f32, y: f32, width: f32, height: f32) -> Area {
    Area {
        x,
        y,
        width,
        height,
    }
}

#[derive(Clone, Copy)]
enum Align {
    Start,
    Middle,
    End,
}

/// One line of type, `at` the start of its baseline.
#[derive(Clone, Copy)]
pub struct Line<'a> {
    text: &'a str,
    at: (f32, f32),
    size: f32,
    color: Color,
    align: Align,
    width: f32,
    quiet: bool,
}

pub fn line(text: &str, at: (f32, f32), size: f32, color: Color) -> Line<'_> {
    Line {
        text,
        at,
        size,
        color,
        align: Align::Start,
        width: f32::MAX,
        quiet: false,
    }
}

impl Line<'_> {
    /// `at` is its middle.
    pub fn centered(self) -> Self {
        Self {
            align: Align::Middle,
            ..self
        }
    }

    /// `at` is its end.
    pub fn ended(self) -> Self {
        Self {
            align: Align::End,
            ..self
        }
    }

    /// Longer text is set smaller to stay within `width`, and cut off where
    /// it would become too small to read.
    pub fn within(self, width: f32) -> Self {
        Self { width, ..self }
    }

    pub fn quiet(self) -> Self {
        Self {
            quiet: true,
            ..self
        }
    }
}

/// How a mascot stands: what it is doing, where its middle is, how big it is
/// and how far it leans, in degrees.
#[derive(Clone, Copy)]
pub struct Stance {
    pub act: Act,
    pub at: (f32, f32),
    pub size: f32,
    pub lean: f32,
}

pub fn stance(act: Act, at: (f32, f32), size: f32) -> Stance {
    Stance {
        act,
        at,
        size,
        lean: 0.,
    }
}

impl Stance {
    pub fn leaning(self, lean: f32) -> Self {
        Self { lean, ..self }
    }
}

pub struct Canvas {
    svg: String,
    locale: Locale,
    clips: usize,
}

impl Canvas {
    /// A sheet of `ground` with the app's name and website on top in `ink`.
    pub fn new(locale: Locale, name: &str, ground: Color, ink: Color) -> Self {
        let mut canvas = Self {
            svg: format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="{}">"#,
                families(locale)
            ),
            locale,
            clips: 0,
        };
        canvas.rect(area(0., 0., WIDTH, HEIGHT), 0., ground);
        canvas.mark(area(MARGIN, 66., 44., 44.), ink);
        canvas.write(line(name, (MARGIN + 58., 99.), 32., ink));
        let website = WEBSITE.trim_start_matches("https://www.");
        canvas.write(line(website, (WIDTH - MARGIN, 99.), 32., ink).ended());
        canvas
    }

    /// Any other SVG, with all its values already safe to set.
    pub fn put(&mut self, part: std::fmt::Arguments) {
        let _ = self.svg.write_fmt(part);
    }

    pub fn rect(&mut self, area: Area, radius: f32, color: Color) {
        self.put(format_args!(
            r##"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="#{color:06x}"/>"##,
            area.x, area.y, area.width, area.height
        ));
    }

    /// `data` in the path language of SVG.
    pub fn path(&mut self, data: &str, color: Color) {
        self.put(format_args!(r##"<path d="{data}" fill="#{color:06x}"/>"##));
    }

    /// What `inside` draws shows only within `area`.
    pub fn clipped(&mut self, area: Area, radius: f32, inside: impl FnOnce(&mut Self)) {
        self.clips += 1;
        let id = self.clips;
        self.put(format_args!(
            r#"<clipPath id="clip-{id}"><rect x="{}" y="{}" width="{}" height="{}" rx="{radius}"/></clipPath><g clip-path="url(#clip-{id})">"#,
            area.x, area.y, area.width, area.height
        ));
        inside(self);
        self.svg.push_str("</g>");
    }

    pub fn turned(&mut self, degrees: f32, around: (f32, f32), inside: impl FnOnce(&mut Self)) {
        self.put(format_args!(
            r#"<g transform="rotate({degrees} {} {})">"#,
            around.0, around.1
        ));
        inside(self);
        self.svg.push_str("</g>");
    }

    pub fn write(&mut self, line: Line) {
        let mut text = plain(line.text);
        if text.is_empty() {
            return;
        }
        while fit(&text, line.size, line.width) < SMALLEST.min(line.size) {
            text = shorter(&text);
        }
        let size = fit(&text, line.size, line.width);
        let spacing = spacing(&text, line.size);
        let anchor = match line.align {
            Align::Start => "start",
            Align::Middle => "middle",
            Align::End => "end",
        };
        self.put(format_args!(
            r##"<text x="{}" y="{}" font-size="{size}" font-weight="500" letter-spacing="{}" text-anchor="{anchor}" fill="#{:06x}" fill-opacity="{}">{}</text>"##,
            line.at.0,
            line.at.1,
            size * spacing,
            line.color,
            if line.quiet { 0.78 } else { 1. },
            escape(&text),
        ));
    }

    fn mark(&mut self, at: Area, color: Color) {
        let start = MARK.find("<path").unwrap_or_default();
        let end = MARK.rfind("</svg>").unwrap_or(MARK.len());
        let path = MARK[start..end].replace("currentColor", &format!("#{color:06x}"));
        self.put(format_args!(
            r#"<svg x="{}" y="{}" width="{}" height="{}" viewBox="390 386 484 484">{path}</svg>"#,
            at.x, at.y, at.width, at.height
        ));
    }

    /// One of the house's own, by mascot and colour.
    pub fn mascot(&mut self, (mascot, color): (&str, &str), stance: Stance) {
        self.avatar(
            &InternAvatar {
                mascot: mascot.into(),
                color: color.into(),
            },
            stance,
        );
    }

    /// An Intern with the picture it was given, or else its mascot.
    pub fn intern(&mut self, face: &InternFace, stance: Stance) {
        let Some(image) = face.image.as_deref().filter(|image| avatar_image_ok(image)) else {
            return self.avatar(&face.avatar, stance);
        };
        let side = stance.size * 0.8;
        let (x, y) = (stance.at.0 - side / 2., stance.at.1 - side / 2.);
        self.clipped(area(x, y, side, side), side / 2., |canvas| {
            canvas.put(format_args!(
                r#"<image x="{x}" y="{y}" width="{side}" height="{side}" preserveAspectRatio="xMidYMid slice" href="{image}"/>"#
            ));
        });
    }

    fn avatar(&mut self, avatar: &InternAvatar, stance: Stance) {
        let (mascot, color) = resolve(avatar);
        self.put(format_args!(
            r#"<g transform="translate({} {}) rotate({}) scale({})">"#,
            stance.at.0,
            stance.at.1,
            stance.lean,
            stance.size / SIDE as f32
        ));
        for layer in draw(&still_pose(mascot, stance.act), color.body) {
            self.put(format_args!(
                r##"<path d="{}" fill="#{:06x}" fill-opacity="{}"/>"##,
                layer.svg(),
                layer.color,
                layer.alpha,
            ));
        }
        self.svg.push_str("</g>");
    }

    /// The poster as a base64 PNG, or nothing if it cannot be drawn.
    pub fn png(mut self) -> Option<String> {
        self.svg.push_str("</svg>");
        let options = usvg::Options {
            font_family: "Geist".into(),
            fontdb: fonts(self.locale),
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_str(&self.svg, &options).ok()?;
        let mut pixels = Pixmap::new(WIDTH as u32, HEIGHT as u32)?;
        resvg::render(&tree, Transform::identity(), &mut pixels.as_mut());
        encode(&pixels).ok()
    }
}

/// Twelve posters travel in one message, so they are packed well, without the
/// transparency none of them has. That is less than a third of the usual size.
fn encode(pixels: &Pixmap) -> Result<String, png::EncodingError> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, pixels.width(), pixels.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Balanced);
    let opaque: Vec<u8> = pixels
        .data()
        .chunks_exact(4)
        .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
        .collect();
    encoder.write_header()?.write_image_data(&opaque)?;
    Ok(STANDARD.encode(file))
}

/// `size`, or the largest below it at which `text` stays within `width`.
pub fn fit(text: &str, size: f32, width: f32) -> f32 {
    let text = plain(text);
    let wide = advance(&text) + text.chars().count() as f32 * spacing(&text, size);
    size.min(width / wide.max(0.01))
}

/// One letter less, and dots in its place.
fn shorter(text: &str) -> String {
    let mut letters: Vec<char> = text.trim_end_matches('…').chars().collect();
    letters.pop();
    let kept: String = letters.into_iter().collect();
    format!("{}…", kept.trim_end())
}

/// `share` of the way from one colour to another.
pub fn mix(from: Color, to: Color, share: f32) -> Color {
    [16, 8, 0].into_iter().fold(0, |mixed, shift| {
        let part = |color: Color| (color >> shift & 0xff) as f32;
        let value = part(from) + (part(to) - part(from)) * share.clamp(0., 1.);
        mixed | (value.round() as Color) << shift
    })
}

/// Whether this computer has the letters of `sample`. Geist covers the Latin
/// languages; the rest come from the system, which may lack them.
pub fn can_write(locale: Locale, sample: &str) -> bool {
    let fonts = fonts(locale);
    sample
        .chars()
        .filter(|letter| !letter.is_ascii())
        .all(|letter| {
            fonts.faces().any(|face| {
                fonts
                    .with_face_data(face.id, |data, index| {
                        ttf_parser::Face::parse(data, index)
                            .ok()?
                            .glyph_index(letter)
                    })
                    .flatten()
                    .is_some()
            })
        })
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
    if matches!(locale, Locale::En | Locale::Fr | Locale::De) {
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

/// Without the invisible direction marks messages put around their values.
pub fn plain(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Between letters, in ems: large Latin type is set tighter, as on the
/// website. Square letters have no room to lose.
fn spacing(text: &str, size: f32) -> f32 {
    if text.chars().any(|letter| width(letter).is_none()) {
        0.
    } else if size > 100. {
        -0.055
    } else if size > 40. {
        -0.03
    } else {
        -0.01
    }
}

/// How wide `text` is in ems, without the spacing. Letters Geist lacks are
/// taken as square.
fn advance(text: &str) -> f32 {
    text.chars().map(|letter| width(letter).unwrap_or(1.)).sum()
}

fn width(letter: char) -> Option<f32> {
    static FACE: OnceLock<Option<ttf_parser::Face<'static>>> = OnceLock::new();
    let face = FACE
        .get_or_init(|| ttf_parser::Face::parse(MEDIUM, 0).ok())
        .as_ref()?;
    let units = face.glyph_hor_advance(face.glyph_index(letter)?)?;
    Some(f32::from(units) / f32::from(face.units_per_em()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_mix_channel_by_channel() {
        assert_eq!(mix(0x000000, 0xff8040, 0.), 0x000000);
        assert_eq!(mix(0x000000, 0xff8040, 1.), 0xff8040);
        assert_eq!(mix(0x102030, 0x304050, 0.5), 0x203040);
    }

    #[test]
    fn long_text_shrinks_until_it_has_to_be_cut() {
        assert_eq!(fit("Scout", 48., 214.), 48.);
        assert!(fit("Bartholomew the Third", 48., 214.) < SMALLEST);
        let mut name = String::from("Bartholomew the Third");
        while fit(&name, 48., 214.) < SMALLEST {
            name = shorter(&name);
        }
        assert!(
            name.starts_with("Bartholomew") && name.ends_with('…'),
            "{name}"
        );
    }

    #[test]
    fn text_cannot_leave_its_place_in_the_drawing() {
        assert_eq!(escape("<b>&"), "&lt;b>&amp;");
    }
}
