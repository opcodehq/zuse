//! A chapter: the headings, text, lists, tables and pictures of its page.
//!
//! How a page is laid out is left to whoever draws it. Of the book's own
//! styling only what the text means is kept: emphasis, what is centered and
//! what is hidden.
use super::css::{Css, Look};
use crate::{
    Result,
    blocks::{Flow, MAX_TABLE_COLUMNS, Runs, Section, SectionBuilder, code, picture},
    numerals::{column_name, roman},
    package::{Package, resolve},
    style::{Shift, TextStyle},
    text::{inside_link, outside_link},
    xml::{self, Element, Node},
};
use std::mem;
use zuse_markdown::{Block, parser::InlineImage};

/// Elements that start on a line of their own.
const BLOCKS: [&str; 35] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "ul",
];

/// Elements that hold nothing to read. `rp` is the brackets around `rt`,
/// which are added here whether or not the page has them.
const UNREAD: [&str; 11] = [
    "annotation",
    "annotation-xml",
    "audio",
    "head",
    "iframe",
    "noscript",
    "rp",
    "script",
    "style",
    "template",
    "video",
];

/// Parts of a formula that a line of text can't show.
const STACKED: [&str; 10] = [
    "mfrac",
    "mover",
    "mroot",
    "msqrt",
    "msub",
    "msubsup",
    "msup",
    "mtable",
    "munder",
    "munderover",
];

pub(crate) fn read_section(package: &Package, part: &str) -> Result<Section> {
    if is_photo(part) {
        let mut line = Runs::default();
        line.image(picture(part.to_owned(), ""));
        let mut flow = Flow::default();
        flow.paragraph(line, true);
        return Ok(SectionBuilder::default().finish(flow));
    }
    let page = xml::parse_page(&package.read(part)?)?;
    let chapter = Chapter {
        package,
        part,
        css: Css::read(package, part, &page),
    };
    let flow = chapter.flow(&page, Context::default());
    Ok(SectionBuilder::default().finish(flow))
}

/// Whether a chapter is a picture instead of a page, as in some comics.
fn is_photo(part: &str) -> bool {
    let extension = part.rsplit('.').next().unwrap_or_default();
    ["jpg", "jpeg", "png", "gif", "webp"]
        .iter()
        .any(|photo| extension.eq_ignore_ascii_case(photo))
}

struct Chapter<'a> {
    package: &'a Package,
    part: &'a str,
    css: Css,
}

/// What the elements around a piece of text say about it.
#[derive(Clone, Copy, Default)]
struct Context<'a> {
    text: TextStyle,
    link: Option<&'a str>,
    heading: Option<u8>,
    centered: bool,
    /// Lists have neither bullets nor numbers.
    unmarked: bool,
}

impl<'a> Context<'a> {
    /// What to say about the text in `element`, unless it isn't shown.
    fn inside(self, element: &Element, look: Look) -> Option<Self> {
        let name = element.name.as_str();
        let text = look.text.over(style_of(name)).over(self.text);
        let is_shown = !UNREAD.contains(&name)
            && element.attr("hidden").is_none()
            && text.hidden != Some(true);
        is_shown.then_some(Self {
            text,
            heading: heading_level(name).or(self.heading),
            centered: look.centered.unwrap_or(self.centered || name == "center"),
            // The standard says so for the contents of a book.
            unmarked: look.unmarked.unwrap_or(self.unmarked || name == "nav"),
            ..self
        })
    }
}

impl Chapter<'_> {
    /// Everything in `parent` as blocks.
    fn flow(&self, parent: &Element, context: Context) -> Flow {
        let mut writer = Writer {
            chapter: self,
            flow: Flow::default(),
            line: Runs::default(),
        };
        writer.content(parent, context);
        writer.end_line(context);
        writer.flow
    }

    /// Where a link leads: another place in the book, or an address outside.
    fn link(&self, address: &str) -> Option<String> {
        match resolve(self.part, address) {
            Some((part, place)) if part == self.part && place.is_some() => {
                Some(inside_link("", place.as_deref()))
            }
            Some((part, place)) if self.package.contains(&part) => {
                Some(inside_link(&part, place.as_deref()))
            }
            _ => outside_link(address),
        }
    }
}

/// Writes a page one element at a time.
struct Writer<'a> {
    chapter: &'a Chapter<'a>,
    flow: Flow,
    /// The paragraph being written.
    line: Runs,
}

impl Writer<'_> {
    /// Ends the paragraph being written, if there is one.
    fn end_line(&mut self, context: Context) {
        let line = mem::take(&mut self.line);
        match context.heading {
            Some(level) => self.flow.heading(level, line, context.centered),
            None => self.flow.paragraph(line, context.centered),
        }
    }

    fn content(&mut self, parent: &Element, context: Context) {
        for node in &parent.nodes {
            match node {
                Node::Text(text) => self.text(text, context),
                Node::Element(element) => self.element(element, context),
            }
        }
    }

    /// Adds text the way a page shows it, with any space as a single one.
    fn text(&mut self, text: &str, context: Context) {
        let mut shown = String::with_capacity(text.len());
        let mut after_space = self.line.ends_with_space();
        for character in text.chars() {
            let is_space = character.is_ascii_whitespace();
            if !is_space {
                shown.push(character);
            } else if !after_space {
                shown.push(' ');
            }
            after_space = is_space;
        }
        context.text.write(&shown, context.link, &mut self.line);
    }

    fn element(&mut self, element: &Element, around: Context) {
        let look = self.chapter.css.look(element);
        let Some(context) = around.inside(element, look) else {
            return;
        };
        let name = element.name.as_str();
        let is_block = look.block.unwrap_or_else(|| BLOCKS.contains(&name));
        if is_block {
            self.end_line(around);
        }
        self.flow.mark(element.attr("id"));
        match name {
            "a" => {
                self.flow.mark(element.attr("name"));
                let link = element
                    .attr("href")
                    .and_then(|address| self.chapter.link(address));
                let link = link.as_deref().or(around.link);
                self.content(element, Context { link, ..context });
            }
            "br" => context.text.write("\n", context.link, &mut self.line),
            "hr" => self.flow.push(Block::Rule, false),
            "img" | "image" => self.image(element, context),
            // A drawing shows if it holds a picture or is a page by itself.
            "svg" => match element.find("image") {
                Some(image) => self.image(image, context),
                None if self.chapter.part.ends_with(".svg") => {
                    self.line.image(picture(self.chapter.part.to_owned(), ""));
                }
                None => {}
            },
            // A formula that isn't one line of text reads as its description.
            "math"
                if STACKED.iter().any(|part| element.find(part).is_some())
                    && let Some(text) = element.attr("alttext") =>
            {
                self.text(text, context);
            }
            "pre" => {
                let text = element.text();
                if !text.trim().is_empty() {
                    self.flow
                        .push(code(text.trim_matches('\n').to_owned()), false);
                }
            }
            "blockquote" => {
                let content = self.chapter.flow(element, context);
                self.flow.quote(content);
            }
            "ul" | "ol" => {
                self.list(element, 0, context);
                self.flow.end_list();
            }
            "table" => self.table(element, context),
            "q" => {
                self.text("“", context);
                self.content(element, context);
                self.text("”", context);
            }
            // How to say the characters before it.
            "rt" => {
                self.text("(", context);
                self.content(element, context);
                self.text(")", context);
            }
            _ => self.content(element, context),
        }
        if is_block {
            self.end_line(context);
        }
    }

    fn image(&mut self, image: &Element, context: Context) {
        let alt = image.attr("alt").unwrap_or_default();
        let source = image
            .attr("src")
            .or_else(|| image.attr("href"))
            .and_then(|address| match resolve(self.chapter.part, address) {
                Some((part, _)) => self.chapter.package.contains(&part).then_some(part),
                None => outside_link(address),
            });
        let Some(source) = source else {
            return self.text(alt, context);
        };
        let size = |side| {
            image
                .attr(side)
                .and_then(|size| size.trim_end_matches("px").parse().ok())
                .filter(|size| *size > 0)
        };
        self.line.image(InlineImage {
            link: context.link.map(str::to_owned),
            width: size("width"),
            height: size("height"),
            ..picture(source, alt)
        });
    }

    /// What an entry of a list or a cell of a table holds.
    fn part(&mut self, element: &Element, around: Context) -> Flow {
        self.flow.mark(element.attr("id"));
        around
            .inside(element, self.chapter.css.look(element))
            .map_or_else(Flow::default, |context| self.chapter.flow(element, context))
    }

    fn list(&mut self, list: &Element, level: usize, context: Context) {
        let number = |element: &Element, name| element.attr(name)?.trim().parse::<usize>().ok();
        let mut count = number(list, "start").unwrap_or(1);
        for child in list.elements() {
            match child.name.as_str() {
                "li" => {
                    count = number(child, "value").unwrap_or(count);
                    let look = self.chapter.css.look(child);
                    let label = if look.unmarked.unwrap_or(context.unmarked) {
                        Some(String::new())
                    } else {
                        (list.name == "ol")
                            .then(|| format!("{}.", item_number(count, list.attr("type"))))
                    };
                    count = count.saturating_add(1);
                    let content = self.part(child, context);
                    self.flow.item(level, label, content);
                }
                // Belongs inside the item before it, which pages forget.
                "ul" | "ol" => self.list(child, level + 1, context),
                _ => self.element(child, context),
            }
        }
    }

    fn table(&mut self, table: &Element, context: Context) {
        let mut rows = Vec::new();
        let mut has_header = false;
        // For how many more rows a cell from above takes up each column.
        let mut taken: Vec<usize> = Vec::new();
        for (group, row) in table_rows(table) {
            let mut cells = Vec::new();
            let mut only_headings = true;
            for cell in row.elements() {
                if !matches!(cell.name.as_str(), "td" | "th") {
                    continue;
                }
                only_headings &= cell.name == "th";
                skip_taken(&mut cells, &mut taken);
                if cells.len() >= MAX_TABLE_COLUMNS {
                    break;
                }
                let span = |name| {
                    let span = cell.attr(name).and_then(|span| span.parse::<usize>().ok());
                    span.unwrap_or(1).max(1)
                };
                let start = cells.len();
                cells.push(self.part(cell, context));
                let end = (start + span("colspan")).min(MAX_TABLE_COLUMNS);
                cells.resize_with(end, Flow::default);
                taken.resize(taken.len().max(end), 0);
                taken[start..end].fill(span("rowspan") - 1);
            }
            // Cells from above can also stand past the end of the row.
            let reach = taken.iter().rposition(|rows| *rows > 0);
            for rows in taken
                .iter_mut()
                .take(reach.map_or(0, |last| last + 1))
                .skip(cells.len())
            {
                *rows = rows.saturating_sub(1);
                cells.push(Flow::default());
            }
            if !cells.is_empty() {
                has_header |= rows.is_empty() && (group == "thead" || only_headings);
                rows.push(cells);
            }
        }
        if let Some(caption) = table.child("caption") {
            self.element(caption, context);
        }
        self.flow.table(rows, has_header);
    }
}

/// Leaves room for the cells that reach into this row from above.
fn skip_taken(cells: &mut Vec<Flow>, taken: &mut [usize]) {
    while let Some(rows) = taken.get_mut(cells.len()).filter(|rows| **rows > 0) {
        *rows -= 1;
        cells.push(Flow::default());
    }
}

/// The rows of a table, each with the name of the part it is in.
fn table_rows(table: &Element) -> Vec<(&str, &Element)> {
    let mut rows = Vec::new();
    for child in table.elements() {
        match child.name.as_str() {
            "tr" => rows.push(("tbody", child)),
            group @ ("thead" | "tbody" | "tfoot") => rows.extend(
                child
                    .elements()
                    .filter(|row| row.name == "tr")
                    .map(|row| (group, row)),
            ),
            _ => {}
        }
    }
    rows
}

fn item_number(count: usize, kind: Option<&str>) -> String {
    let text = match kind {
        Some("a" | "A") if count > 0 => Some(column_name(count - 1).to_lowercase()),
        Some("i" | "I") => roman(count as u64),
        _ => None,
    };
    match (text, kind) {
        (Some(text), Some("A" | "I")) => text.to_uppercase(),
        (Some(text), _) => text,
        (None, _) => count.to_string(),
    }
}

fn heading_level(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [b'h', level @ b'1'..=b'6'] => Some(level - b'0'),
        _ => None,
    }
}

/// How text in this element looks unless the book says otherwise.
fn style_of(name: &str) -> TextStyle {
    let mut style = TextStyle::default();
    match name {
        "b" | "strong" | "dt" | "th" => style.bold = Some(true),
        "i" | "em" | "cite" | "dfn" | "var" => style.italic = Some(true),
        "u" | "ins" => style.underline = Some(true),
        "s" | "strike" | "del" => style.strikethrough = Some(true),
        "code" | "kbd" | "samp" | "tt" => style.code = Some(true),
        "sup" => style.shift = Some(Shift::Above),
        "sub" => style.shift = Some(Shift::Below),
        _ => {}
    }
    style
}
