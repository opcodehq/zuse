//! One poster: an SVG put together shape by shape, then drawn to a PNG on
//! this computer.
use crate::{
    dither::{Shade, dots},
    fonts::{Own, Run, database, runs},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use resvg::{
    tiny_skia::{self, Pixmap, Transform},
    usvg,
};
use std::fmt::Write as _;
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
    font: Own,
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
        font: Own::Geist,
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

    /// As on a form or a receipt.
    pub fn mono(self) -> Self {
        Self {
            font: Own::Mono,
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
    ground: Color,
    locale: Locale,
    clips: usize,
    fills: usize,
    /// Whether the app's own fonts have every letter so far.
    own: bool,
}

impl Canvas {
    pub fn new(locale: Locale, ground: Color) -> Self {
        Self {
            svg: format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="Geist">"#
            ),
            ground,
            locale,
            clips: 0,
            fills: 0,
            own: true,
        }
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

    /// Fills `area` with dots of `cell` pixels in two colours, as `shade` says
    /// for the middle of each, counted from the corner of `area`.
    pub fn dither(
        &mut self,
        area: Area,
        cell: f32,
        colors: [Color; 2],
        shade: impl Fn(f32, f32) -> Shade,
    ) {
        let cells = |length: f32| (length / cell).round() as usize;
        let middle = |index: usize| (index as f32 + 0.5) * cell;
        let grid = (cells(area.width), cells(area.height));
        let drawn = dots(grid, |column, row| shade(middle(column), middle(row)));
        for (color, dots) in colors.into_iter().zip(drawn) {
            let mut path = String::new();
            for (column, row, length) in dots {
                let (x, y) = (column as f32 * cell, row as f32 * cell);
                let length = length as f32 * cell;
                let _ = write!(
                    path,
                    "M{} {}h{length}v{cell}h-{length}z",
                    area.x + x,
                    area.y + y
                );
            }
            self.path(&path, color);
        }
    }

    /// [`Self::dither`] in one colour, `shade` being how solid it is.
    pub fn shade(&mut self, area: Area, cell: f32, color: Color, shade: impl Fn(f32, f32) -> f32) {
        self.dither(area, cell, [color; 2], |x, y| Shade {
            amount: shade(x, y),
            second: 0.,
        });
    }

    /// `size`, or the largest below it at which `text` stays within `width`.
    pub fn fit(&self, text: &str, size: f32, width: f32) -> f32 {
        fit(&runs(&plain(text), Own::Geist, self.locale), size, width)
    }

    /// How far one line of `text` reaches at `size`.
    pub fn width(&self, text: &str, size: f32) -> f32 {
        let runs = runs(&plain(text), Own::Geist, self.locale);
        size * across(&runs, size)
    }

    /// `text` in as few lines as stay within `width` at `size`, as even as
    /// they get, broken where its language breaks lines.
    pub fn wrapped(&self, text: &str, size: f32, width: f32) -> Vec<String> {
        let text = plain(text);
        let widest = self.broken(&text, size, width);
        let narrower = (1..10).map(|step| width * (1. - 0.05 * step as f32));
        narrower
            .map(|width| self.broken(&text, size, width))
            .take_while(|lines| lines.len() == widest.len())
            .last()
            .unwrap_or(widest)
    }

    fn broken(&self, text: &str, size: f32, width: f32) -> Vec<String> {
        let mut lines = vec![String::new()];
        for word in words(text) {
            let line = lines.last_mut().expect("there is always a line");
            let longer = format!("{line}{word}");
            if line.is_empty() || self.fit(longer.trim_end(), size, width) >= size {
                *line = longer;
            } else {
                lines.push(word.to_owned());
            }
        }
        lines
    }

    pub fn write(&mut self, line: Line) {
        let mut text = plain(line.text);
        if text.is_empty() {
            return;
        }
        let mut set = runs(&text, line.font, self.locale);
        while fit(&set, line.size, line.width) < SMALLEST.min(line.size) {
            text = shorter(&text);
            set = runs(&text, line.font, self.locale);
        }
        let runs = set;
        let size = fit(&runs, line.size, line.width);
        let spacing = size * spacing(&runs, line.size);
        let across = size * runs.iter().map(|run| run.width).sum::<f32>();
        let (before, anchor) = match line.align {
            Align::Start => (0., "start"),
            Align::Middle => (across / 2., "middle"),
            Align::End => (across, "end"),
        };
        // The library knows best how wide a single run is.
        let (mut x, anchor) = match runs.len() {
            1 => (line.at.0, anchor),
            _ => (line.at.0 - before, "start"),
        };
        for run in &runs {
            let family = run.family.as_deref().unwrap_or(line.font.name());
            self.own &= run.family.is_none();
            self.put(format_args!(
                r##"<text x="{x}" y="{}" xml:space="preserve" font-family="'{}'" font-size="{size}" font-weight="500" letter-spacing="{spacing}" text-anchor="{anchor}" fill="#{:06x}" fill-opacity="{}">{}</text>"##,
                line.at.1,
                escape(family),
                line.color,
                if line.quiet { 0.78 } else { 1. },
                escape(&run.text),
            ));
            x += size * run.width;
        }
    }

    /// The app's logo.
    pub fn mark(&mut self, at: Area, color: Color) {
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
        let layers = draw(&still_pose(mascot, stance.act), color.body);
        for layer in layers {
            if let Some(((x, y), radius, stops)) = layer.gradient() {
                self.fills += 1;
                let id = self.fills;
                self.put(format_args!(
                    r#"<radialGradient id="fill-{id}" gradientUnits="userSpaceOnUse" cx="{x:.1}" cy="{y:.1}" r="{radius:.1}">"#
                ));
                for (at, color) in stops {
                    self.put(format_args!(
                        r##"<stop offset="{at}" stop-color="#{color:06x}"/>"##
                    ));
                }
                self.put(format_args!(
                    r#"</radialGradient><path d="{}" fill="url(#fill-{id})" fill-opacity="{}"/>"#,
                    layer.svg(),
                    layer.alpha,
                ));
                continue;
            }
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
    pub fn png(self) -> Option<String> {
        let mut pixels = Pixmap::new(WIDTH as u32, HEIGHT as u32)?;
        let [_, red, green, blue] = self.ground.to_be_bytes();
        pixels.fill(tiny_skia::Color::from_rgba8(red, green, blue, 255));
        let tree = self.laid_out()?;
        resvg::render(&tree, Transform::identity(), &mut pixels.as_mut());
        encode(&pixels).ok()
    }

    /// How much of what is drawn covers each `cell` of the poster, without its
    /// ground: a function of a place on it.
    pub fn coverage(self, cell: f32) -> impl Fn(f32, f32) -> f32 {
        let (columns, rows) = ((WIDTH / cell) as u32, (HEIGHT / cell).ceil() as u32);
        let drawn = Pixmap::new(columns, rows)
            .zip(self.laid_out())
            .map(|(mut pixels, tree)| {
                let smaller = Transform::from_scale(1. / cell, 1. / cell);
                resvg::render(&tree, smaller, &mut pixels.as_mut());
                pixels
            });
        move |x, y| {
            let place = ((x / cell) as u32, (y / cell) as u32);
            let pixel = drawn.as_ref().and_then(|p| p.pixel(place.0, place.1));
            pixel.map_or(0., |pixel| f32::from(pixel.alpha()) / 255.)
        }
    }

    fn laid_out(mut self) -> Option<usvg::Tree> {
        self.svg.push_str("</svg>");
        let options = usvg::Options {
            font_family: "Geist".into(),
            fontdb: database(!self.own),
            ..usvg::Options::default()
        };
        usvg::Tree::from_str(&self.svg, &options).ok()
    }

    /// How many letters are drawn as a box, for want of a font.
    #[cfg(test)]
    pub fn boxes(self) -> usize {
        fn within(group: &usvg::Group) -> usize {
            let boxes = group.children().iter().map(|node| match node {
                usvg::Node::Group(group) => within(group),
                usvg::Node::Text(text) => {
                    let glyphs = text.layouted().iter().flat_map(|s| &s.positioned_glyphs);
                    glyphs.filter(|glyph| glyph.id.0 == 0).count()
                }
                _ => 0,
            });
            boxes.sum()
        }
        within(self.laid_out().unwrap().root())
    }
}

/// The posters travel in one message, so they are packed well, without the
/// transparency none of them has. That is less than a third of the usual size.
fn encode(pixels: &Pixmap) -> Result<String, png::EncodingError> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, pixels.width(), pixels.height());
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_compression(png::Compression::Balanced);
    let opaque: Vec<u8> = pixels
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[red, green, blue, _]| [*red, *green, *blue])
        .collect();
    encoder.write_header()?.write_image_data(&opaque)?;
    Ok(STANDARD.encode(file))
}

/// `size`, or the largest below it at which `runs` stay within `width`.
fn fit(runs: &[Run], size: f32, width: f32) -> f32 {
    size.min(width / across(runs, size).max(0.01))
}

/// The width of `runs` in ems, spaced as at `size`.
fn across(runs: &[Run], size: f32) -> f32 {
    let letters: usize = runs.iter().map(|run| run.text.chars().count()).sum();
    let ems: f32 = runs.iter().map(|run| run.width).sum();
    ems + letters as f32 * spacing(runs, size)
}

/// `text` in the parts a line can break between: words with the space after
/// them, and single letters where a language has no spaces. A mark stays with
/// the letter before it.
fn words(text: &str) -> Vec<&str> {
    let unspaced = |letter: char| letter >= '\u{2e80}';
    let mark = |letter: char| "、。，．・！？：；）」』ー％…".contains(letter);
    let mut words = Vec::new();
    let mut start = 0;
    let mut before = None;
    for (at, letter) in text.char_indices() {
        let breaks = before.is_some_and(|before: char| {
            let after_space = before.is_whitespace() && !letter.is_whitespace();
            after_space || (unspaced(before) && unspaced(letter) && !mark(letter))
        });
        if breaks {
            words.push(&text[start..at]);
            start = at;
        }
        before = Some(letter);
    }
    words.push(&text[start..]);
    words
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

/// Without the invisible direction marks messages put around their values, and
/// with a space Geist has for the wide one in Japanese and Chinese names.
pub fn plain(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
        .replace('\u{3000}', " ")
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
}

/// Between letters, in ems: large Latin type is set tighter, as on the
/// website. Square letters have no room to lose.
fn spacing(runs: &[Run], size: f32) -> f32 {
    if runs.iter().any(|run| run.family.is_some()) {
        0.
    } else if size > 100. {
        -0.055
    } else if size > 40. {
        -0.03
    } else {
        -0.01
    }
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
        let size = |name: &str| fit(&runs(name, Own::Geist, Locale::En), 48., 214.);
        assert_eq!(size("Scout"), 48.);
        assert!(size("Bartholomew the Third") < SMALLEST);
        let mut name = String::from("Bartholomew the Third");
        while size(&name) < SMALLEST {
            name = shorter(&name);
        }
        assert!(
            name.starts_with("Bartholomew") && name.ends_with('…'),
            "{name}"
        );
    }

    #[test]
    fn lines_break_between_words_or_letters_without_spaces() {
        assert_eq!(words("One turn ran"), ["One ", "turn ", "ran"]);
        assert_eq!(words("記録、Zuse 3"), ["記", "録、Zuse ", "3"]);
        let canvas = Canvas::new(Locale::En, 0);
        let lines = canvas.wrapped("One turn ran for a while", 40., 300.);
        assert!(lines.len() > 1 && lines.concat() == "One turn ran for a while");
    }

    #[test]
    fn text_cannot_leave_its_place_in_the_drawing() {
        assert_eq!(escape("<b>&"), "&lt;b>&amp;");
    }
}
