//! Word documents: the body's paragraphs, lists, tables and pictures.
//!
//! Headers, footers, notes, comments and drawn shapes are left out. Tracked
//! changes read as if they were accepted.
mod inline;
mod numbering;
mod styles;
#[cfg(test)]
mod tests;

use crate::{
    Error, Result,
    blocks::{Flow, MAX_TABLE_COLUMNS, Runs, Section, SectionBuilder},
    package::{Package, Relationships},
    text::TextDocument,
    xml::{Element, XmlStream},
};
use inline::Field;
use numbering::{Label, Numbering};
use std::io::BufRead;
use styles::{ParagraphStyle, Styles};
use zuse_markdown::InlineStyle;

/// Elements that only wrap others, for example around accepted changes and
/// form controls. Where a file offers a `Choice` and a `Fallback` for older
/// versions of Word, the first is read and the second skipped.
const WRAPPERS: [&str; 10] = [
    "ins",
    "moveTo",
    "sdt",
    "sdtContent",
    "customXml",
    "smartTag",
    "bdo",
    "dir",
    "AlternateContent",
    "Choice",
];

pub(crate) fn open(package: Package) -> Result<TextDocument> {
    let body = package.main_part()?;
    Ok(TextDocument::word(package, body))
}

pub(crate) fn read_section(package: &Package, part: &str) -> Result<Section> {
    let links = package.relationships(part)?;
    let tree = |kind| links.first(kind).map(|part| package.xml(part)).transpose();
    let mut body = Body {
        styles: tree("styles")?
            .map(|root| Styles::read(&root))
            .unwrap_or_default(),
        numbering: tree("numbering")?
            .map(|root| Numbering::read(&root))
            .unwrap_or_default(),
        links,
        fields: Vec::new(),
    };
    let mut package = package.clone();
    let mut xml = XmlStream::new(package.stream(part)?);
    if xml.next_tag()?.is_none_or(|root| root.name != "document") {
        return Err(Error::damaged("not a Word document"));
    }
    let mut section = SectionBuilder::default();
    let mut flow = Flow::default();
    let mut read = || -> Result<()> {
        while body.step(&mut xml, &mut flow)? && section.take(&mut flow) {}
        Ok(())
    };
    match read() {
        // Show as much of a very long document as was read.
        Err(Error::TooLarge) if !section.is_empty() => section.truncate(),
        result => result?,
    }
    Ok(section.finish(flow))
}

/// What reading a paragraph depends on beside the paragraph itself.
struct Body {
    styles: Styles,
    numbering: Numbering,
    links: Relationships,
    /// The fields the text is inside of, which may span paragraphs.
    fields: Vec<Field>,
}

impl Body {
    /// Reads the next piece of the document's body. False at its end.
    fn step(&mut self, xml: &mut XmlStream<impl BufRead>, flow: &mut Flow) -> Result<bool> {
        let Some(tag) = xml.next_tag()? else {
            return Ok(false);
        };
        match tag.name.as_str() {
            "p" => self.paragraph(&xml.read(tag)?, flow),
            "tbl" => self.table(&xml.read(tag)?, flow),
            "bookmarkStart" => flow.mark(tag.attr("name")),
            "Fallback" => drop(xml.read(tag)?),
            // Anything else is a wrapper, whose content comes next.
            _ => {}
        }
        Ok(true)
    }

    /// Reads everything in `parent`, which holds blocks.
    fn blocks(&mut self, parent: &Element, flow: &mut Flow) {
        for child in parent.elements() {
            match child.name.as_str() {
                "p" => self.paragraph(child, flow),
                "tbl" => self.table(child, flow),
                "bookmarkStart" => flow.mark(child.attr("name")),
                name if WRAPPERS.contains(&name) => self.blocks(child, flow),
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, paragraph: &Element, flow: &mut Flow) {
        let properties = paragraph.child("pPr");
        let named = properties
            .and_then(|properties| properties.child("pStyle"))
            .and_then(|style| style.attr("val"));
        let style = properties
            .map(ParagraphStyle::read)
            .unwrap_or_default()
            .over(self.styles.paragraph(named));

        let mut runs = Runs::default();
        // Text boxes are anchored to a paragraph and follow it here.
        let mut boxes = Flow::default();
        self.inline(paragraph, style.text, None, &mut runs, flow, &mut boxes);
        // An instruction ends with its paragraph. One that is never closed
        // must not hide the rest of the document.
        self.fields.retain(|field| field.in_result);

        // An empty paragraph shows nothing but still counts.
        let level = style.list.level.unwrap_or(0);
        let label = style
            .list
            .list
            .as_deref()
            .and_then(|list| self.numbering.next(list, level));
        let centered = style.centered.unwrap_or(false);
        if !runs.is_blank() {
            match (style.heading, label) {
                (Some(level), Some(Label::Text(label))) => {
                    let mut numbered = Runs::default();
                    numbered.text(&format!("{label} "), &InlineStyle::default());
                    numbered.extend(runs.finish());
                    flow.heading(level, numbered, centered);
                }
                (Some(level), _) => flow.heading(level, runs, centered),
                (None, Some(label)) => {
                    let label = match label {
                        Label::Bullet => None,
                        Label::Text(label) => Some(label),
                    };
                    let mut content = Flow::default();
                    content.paragraph(runs, false);
                    flow.item(level, label, content);
                }
                (None, None) => flow.paragraph(runs, centered),
            }
        }
        flow.append(boxes);
    }

    fn table(&mut self, table: &Element, flow: &mut Flow) {
        let properties = table.child("tblPr");
        let style = properties
            .and_then(|properties| properties.child("tblStyle"))
            .and_then(|style| style.attr("val"));
        let look = properties.and_then(|properties| properties.child("tblLook"));
        let styled_header = look.is_some_and(asks_for_header) && self.styles.has_header_row(style);

        let mut has_header = false;
        let mut rows = Vec::new();
        for row in unwrapped(table, "tr") {
            let properties = row.child("trPr");
            let has = |name| properties.is_some_and(|row| row.child(name).is_some());
            if has("del") {
                continue;
            }
            has_header |= rows.is_empty() && (styled_header || has("tblHeader"));
            rows.push(self.row(row, properties));
        }
        flow.table(rows, has_header);
    }

    fn row(&mut self, row: &Element, properties: Option<&Element>) -> Vec<Flow> {
        // Cells that cover several columns keep the ones after them in line.
        let columns = |element: Option<&Element>, name| {
            element
                .and_then(|element| element.child(name))
                .and_then(|span| span.attr("val"))
                .and_then(|span| span.parse::<usize>().ok())
                .unwrap_or(0)
                .min(MAX_TABLE_COLUMNS)
        };
        let mut cells = Vec::new();
        cells.resize_with(columns(properties, "gridBefore"), Flow::default);
        for cell in unwrapped(row, "tc") {
            if cells.len() >= MAX_TABLE_COLUMNS {
                break;
            }
            let mut content = Flow::default();
            self.blocks(cell, &mut content);
            cells.push(content);
            let span = columns(cell.child("tcPr"), "gridSpan");
            cells.resize_with(cells.len() + span.saturating_sub(1), Flow::default);
        }
        cells
    }
}

/// The children of `parent` with this name, looking through wrappers.
fn unwrapped<'a>(parent: &'a Element, name: &str) -> Vec<&'a Element> {
    fn collect<'a>(parent: &'a Element, name: &str, out: &mut Vec<&'a Element>) {
        for child in parent.elements() {
            if child.name == name {
                out.push(child);
            } else if WRAPPERS.contains(&child.name.as_str()) {
                collect(child, name, out);
            }
        }
    }
    let mut out = Vec::new();
    collect(parent, name, &mut out);
    out
}

/// Whether a table wants its style's look for the first row.
fn asks_for_header(look: &Element) -> bool {
    // Older files store the choices as bits.
    let bits = look
        .attr("val")
        .and_then(|bits| u32::from_str_radix(bits, 16).ok());
    look.flag("firstRow") || look.attr("firstRow").is_none() && bits.unwrap_or(0) & 0x20 != 0
}
