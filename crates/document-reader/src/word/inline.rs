//! The text and pictures inside a Word paragraph.
use super::{Body, WRAPPERS, styles};
use crate::{
    blocks::{Flow, Runs, picture},
    package::Target,
    style::TextStyle,
    text::{inside_link, outside_link},
    xml::Element,
};
use zuse_markdown::parser::InlineImage;

/// Sizes in drawings are in units of which an inch has 914400, and a pixel
/// is a 96th of an inch.
const UNITS_PER_PIXEL: u64 = 9525;

/// Text Word works out itself, stored as an instruction and the result it
/// last had: a link, a page number, a table of contents.
#[derive(Default)]
pub(super) struct Field {
    instruction: String,
    link: Option<String>,
    /// Past the instruction, in the part that shows.
    pub(super) in_result: bool,
}

/// What a drawing says about the pictures in it.
struct Frame<'a> {
    alt: String,
    size: Option<(u32, u32)>,
    link: Option<&'a str>,
}

impl Body {
    pub(super) fn inline(
        &mut self,
        parent: &Element,
        base: TextStyle,
        link: Option<&str>,
        out: &mut Runs,
        flow: &mut Flow,
        boxes: &mut Flow,
    ) {
        for child in parent.elements() {
            match child.name.as_str() {
                "r" => self.run(child, base, link, out, boxes),
                "hyperlink" => {
                    let target = self.hyperlink(child);
                    self.inline(child, base, target.as_deref().or(link), out, flow, boxes);
                }
                "fldSimple" => {
                    let target = child.attr("instr").and_then(field_link);
                    self.inline(child, base, target.as_deref().or(link), out, flow, boxes);
                }
                "bookmarkStart" => flow.mark(child.attr("name")),
                name if WRAPPERS.contains(&name) => {
                    self.inline(child, base, link, out, flow, boxes)
                }
                _ => {}
            }
        }
    }

    fn hyperlink(&self, element: &Element) -> Option<String> {
        let place = element.attr("anchor");
        match element.attr("id").and_then(|id| self.links.get(id)) {
            Some(Target::Outside(address)) => outside_link(&match place {
                Some(place) => format!("{address}#{place}"),
                None => address.clone(),
            }),
            _ => place.map(|place| inside_link("", Some(place))),
        }
    }

    fn run(
        &mut self,
        run: &Element,
        base: TextStyle,
        link: Option<&str>,
        out: &mut Runs,
        boxes: &mut Flow,
    ) {
        let properties = run.child("rPr");
        let named = properties
            .and_then(|properties| properties.child("rStyle"))
            .and_then(|style| style.attr("val"));
        let style = properties
            .map(styles::read_text)
            .unwrap_or_default()
            .over(self.styles.text(named))
            .over(base);
        for child in run.elements() {
            match child.name.as_str() {
                "fldChar" => match child.attr("fldCharType") {
                    Some("begin") => self.fields.push(Field::default()),
                    Some("separate") => {
                        if let Some(field) = self.fields.last_mut() {
                            field.link = field_link(&field.instruction);
                            field.in_result = true;
                        }
                    }
                    Some("end") => {
                        self.fields.pop();
                    }
                    _ => {}
                },
                "instrText" => {
                    if let Some(field) = self.fields.last_mut() {
                        field.instruction.push_str(&child.text());
                    }
                }
                _ if style.hidden == Some(true)
                    || self.fields.iter().any(|field| !field.in_result) => {}
                "drawing" | "pict" | "object" | "AlternateContent" => {
                    let link = self.field_link().or(link).map(str::to_owned);
                    self.drawing(child, link.as_deref(), out, boxes);
                }
                name => {
                    let text = match name {
                        "t" => child.text(),
                        "tab" | "ptab" => "    ".into(),
                        "cr" => "\n".into(),
                        // Page and column breaks don't show on one long page.
                        "br" if child.attr("type").is_none_or(|kind| kind == "textWrapping") => {
                            "\n".into()
                        }
                        "noBreakHyphen" => "\u{2011}".into(),
                        "sym" => child.attr("char").and_then(symbol).unwrap_or_default(),
                        // Characters, and how to say them.
                        "ruby" => {
                            let part = |name| child.child(name).map(Element::text);
                            let said = part("rt").unwrap_or_default();
                            format!("{}({said})", part("rubyBase").unwrap_or_default())
                        }
                        _ => continue,
                    };
                    style.write(&text, self.field_link().or(link), out);
                }
            }
        }
    }

    /// The link of the innermost field that is one.
    fn field_link(&self) -> Option<&str> {
        self.fields
            .iter()
            .rev()
            .find_map(|field| field.link.as_deref())
    }

    fn drawing(&mut self, drawing: &Element, link: Option<&str>, out: &mut Runs, boxes: &mut Flow) {
        let mut sources = Vec::new();
        self.pictures(drawing, &mut sources, boxes);
        let named = drawing.find("docPr");
        let own_link = drawing
            .find("hlinkClick")
            .and_then(|click| click.attr("id"))
            .and_then(|id| match self.links.get(id)? {
                Target::Outside(address) => outside_link(address),
                Target::Part(_) => None,
            });
        let frame = Frame {
            alt: named
                .and_then(|named| named.attr("descr").or_else(|| named.attr("title")))
                .unwrap_or_default()
                .to_owned(),
            // A group of pictures shares one size, which fits none of them.
            size: drawing
                .find("extent")
                .filter(|_| sources.len() == 1)
                .and_then(|extent| Some((pixels(extent, "cx")?, pixels(extent, "cy")?))),
            link: own_link.as_deref().or(link),
        };
        for source in sources {
            out.image(InlineImage {
                link: frame.link.map(str::to_owned),
                width: frame.size.map(|(width, _)| width),
                height: frame.size.map(|(_, height)| height),
                ..picture(source, &frame.alt)
            });
        }
    }

    /// Collects the pictures in a drawing, and reads the text boxes in it.
    fn pictures(&mut self, drawing: &Element, sources: &mut Vec<String>, boxes: &mut Flow) {
        for child in drawing.elements() {
            match child.name.as_str() {
                "blip" | "imagedata" => {
                    let id = ["embed", "link", "id"]
                        .iter()
                        .find_map(|name| child.attr(name));
                    sources.extend(id.and_then(|id| self.links.get(id)).and_then(|target| {
                        match target {
                            Target::Part(part) => Some(part.clone()),
                            Target::Outside(address) => outside_link(address),
                        }
                    }));
                }
                "txbxContent" => {
                    // A box has fields of its own.
                    let fields = std::mem::take(&mut self.fields);
                    self.blocks(child, boxes);
                    self.fields = fields;
                }
                // Repeats its neighbour for older versions of Word.
                "Fallback" => {}
                _ => self.pictures(child, sources, boxes),
            }
        }
    }
}

fn pixels(extent: &Element, side: &str) -> Option<u32> {
    let units: u64 = extent.attr(side)?.parse().ok()?;
    u32::try_from(units / UNITS_PER_PIXEL)
        .ok()
        .filter(|pixels| *pixels > 0)
}

/// Where a `HYPERLINK` field leads: an address, a place in the document
/// after `\l`, or both.
fn field_link(instruction: &str) -> Option<String> {
    let rest = instruction.trim_start().strip_prefix("HYPERLINK")?;
    let mut address = None;
    let mut place = None;
    let mut switch = None;
    // Values are quoted; switches are a backslash and a letter.
    for (index, piece) in rest.split('"').enumerate() {
        if index % 2 == 0 {
            switch = piece
                .trim()
                .rsplit(' ')
                .next()
                .and_then(|word| word.strip_prefix('\\'));
        } else {
            match switch {
                Some("l") => place = Some(piece),
                None => address = address.or(Some(piece)),
                Some(_) => {}
            }
        }
    }
    match (address, place) {
        (Some(address), Some(place)) => outside_link(&format!("{address}#{place}")),
        (Some(address), None) => outside_link(address),
        (None, Some(place)) => Some(inside_link("", Some(place))),
        (None, None) => None,
    }
}

/// A character given by its code. Codes from U+F000 are places in a symbol
/// font and mean nothing without it, apart from the usual bullet.
fn symbol(code: &str) -> Option<String> {
    match u32::from_str_radix(code, 16).ok()? {
        0xF0B7 => Some("•".into()),
        0xE000..=0xF8FF => None,
        code => char::from_u32(code).map(String::from),
    }
}
