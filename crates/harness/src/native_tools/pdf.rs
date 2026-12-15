//! PDF text and page images, read in-process so no system tool is required.
use super::error;
use crate::Error;
use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, SoftMask,
        font::{Glyph, GlyphRun},
        interpret_page,
        util::TransformExt,
    },
    hayro_syntax::{LoadPdfError, Pdf, page::Page},
    kurbo::{Affine, BezPath, Point, Rect},
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Longest side of a page image.
const MAX_DIMENSION: f32 = 1568.0;
const MAX_PAGE_TEXT: usize = 256 * 1024;
/// Glyph outlines are drawn on a 1000-unit em.
const EM: f64 = 1000.0;

/// Readers accept a header anywhere in the first kilobyte.
pub fn is_pdf(data: &[u8]) -> bool {
    data[..data.len().min(1024)]
        .windows(5)
        .any(|window| window == b"%PDF-")
}
fn open(data: Vec<u8>) -> Result<Pdf, Error> {
    if !is_pdf(&data) {
        return Err(error("Not a PDF file"));
    }
    Pdf::new(data).map_err(|failure| {
        error(match failure {
            LoadPdfError::Decryption(_) => "The PDF is password protected",
            LoadPdfError::Invalid => "The PDF is damaged or unsupported",
        })
    })
}
fn missing(page: usize, total: usize) -> Error {
    error(&format!("Page {page} does not exist; the PDF has {total}"))
}
/// Pages are one-based, matching what a reader sees.
pub fn text(
    data: Vec<u8>,
    start: usize,
    count: usize,
    cancel: &CancellationToken,
) -> Result<Value, Error> {
    let pdf = open(data)?;
    let total = pdf.pages().len();
    if start == 0 || start > total {
        return Err(missing(start, total));
    }
    let cache = InterpreterCache::new();
    let mut pages = vec![];
    let mut without_text = vec![];
    for (index, page) in pdf.pages().iter().enumerate().skip(start - 1).take(count) {
        super::check(cancel)?;
        let text = page_text(page, &cache);
        if text.is_empty() {
            without_text.push(index + 1);
        }
        pages.push(json!({"page":index + 1,"text":text}));
    }
    let next = start + pages.len();
    Ok(json!({
        "total_pages":total,
        "next_page":(next <= total).then_some(next),
        "pages_without_text":without_text,
        "pages":pages,
    }))
}
/// Render one page as PNG.
pub fn image(data: Vec<u8>, number: usize) -> Result<Vec<u8>, Error> {
    let pdf = open(data)?;
    let page = number
        .checked_sub(1)
        .and_then(|index| pdf.pages().get(index))
        .ok_or_else(|| missing(number, pdf.pages().len()))?;
    let (width, height) = page.render_dimensions();
    let scale = (MAX_DIMENSION / width.max(height)).min(4.0);
    // Also rejects NaN, infinite and degenerate page boxes.
    if !(width * scale >= 1.0 && height * scale >= 1.0) {
        return Err(error("The PDF page has invalid dimensions"));
    }
    hayro::render(
        page,
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &hayro::PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: hayro::vello_cpu::color::palette::css::WHITE,
        },
    )
    .into_png()
    .map_err(|_| error("Could not render the PDF page"))
}
fn page_text<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>) -> String {
    let (width, height) = page.render_dimensions();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0.0, 0.0, width.into(), height.into()),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut device = TextDevice::default();
    interpret_page(page, &mut context, &mut device);
    device
        .text
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}
/// Collects glyphs in content order, inferring spaces and line breaks from
/// their positions because PDFs commonly store neither.
#[derive(Default)]
struct TextDevice {
    text: String,
    /// Where the previous glyph ended.
    end: Option<Point>,
    filled: Option<Affine>,
}
impl TextDevice {
    fn glyph(&mut self, glyph: &Glyph<'_>, transform: Affine) {
        let Some(value) = glyph.as_unicode() else {
            return;
        };
        let origin = transform * Point::ZERO;
        let advance = match glyph {
            Glyph::Outline(glyph) => glyph.advance_width(),
            Glyph::Type3(glyph) => glyph.advance_width(),
        }
        .map_or(EM / 2.0, f64::from);
        // Measure along the writing direction so rotated text stays together.
        let em = transform * Point::new(EM, 0.0) - origin;
        let size = em.hypot();
        if let Some(end) = self.end
            && size > 0.0
        {
            let gap = origin - end;
            let along = gap.dot(em) / size;
            let across = gap.cross(em).abs() / size;
            if across > size * 0.5 || along < -size {
                self.text.push('\n');
            } else if along > size * 0.15 && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
        }
        match value {
            hayro::hayro_interpret::hayro_cmap::BfString::Char(value) => self.text.push(value),
            hayro::hayro_interpret::hayro_cmap::BfString::String(value) => {
                self.text.push_str(&value)
            }
        }
        self.end = Some(transform * Point::new(advance, 0.0));
    }
}
impl<'a> Device<'a> for TextDevice {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, mode: &DrawMode) {
        let first = run
            .glyphs()
            .first()
            .map(|glyph| props.transform * glyph.transform());
        // Filled and stroked text arrives twice at the same position.
        if matches!(mode, DrawMode::Stroke(_)) && first.is_some() && self.filled == first {
            return;
        }
        self.filled = first;
        for glyph in run.glyphs() {
            if self.text.len() >= MAX_PAGE_TEXT {
                return;
            }
            self.glyph(glyph, props.transform * glyph.transform());
        }
    }
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}
