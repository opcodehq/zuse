//! Named styles, reduced to what the document model can show.
use crate::{
    style::{Shift, TextStyle},
    xml::Element,
};
use std::collections::HashMap;

/// How long a chain of styles based on one another is followed.
const MAX_CHAIN: usize = 32;

/// What run properties, `rPr`, say about text.
pub(super) fn read_text(properties: &Element) -> TextStyle {
    // A bare `<b/>` turns formatting on; a value can turn it off.
    let toggle = |name| {
        properties
            .child(name)
            .map(|toggle| !matches!(toggle.attr("val"), Some("0" | "false" | "off" | "none")))
    };
    TextStyle {
        bold: toggle("b"),
        italic: toggle("i"),
        underline: toggle("u"),
        strikethrough: toggle("strike").or_else(|| toggle("dstrike")),
        code: None,
        hidden: toggle("vanish"),
        shift: properties
            .child("vertAlign")
            .map(|align| match align.attr("val") {
                Some("superscript") => Shift::Above,
                Some("subscript") => Shift::Below,
                _ => Shift::None,
            }),
    }
}

/// Where a paragraph stands in a numbered or bulleted list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ListPlace {
    /// `None` when only the level is given.
    pub list: Option<String>,
    pub level: Option<usize>,
    /// How deep the style's name puts the item, whatever its level.
    pub depth: usize,
}

/// What a style, or a paragraph's own properties, say about a paragraph.
#[derive(Debug, Clone, Default)]
pub(super) struct ParagraphStyle {
    pub text: TextStyle,
    pub heading: Option<u8>,
    pub list: ListPlace,
    pub centered: Option<bool>,
}

impl ParagraphStyle {
    /// From paragraph properties, `pPr`.
    pub fn read(properties: &Element) -> Self {
        let value = |parent: &Element, name| {
            parent
                .child(name)
                .and_then(|child| child.attr("val"))
                .map(str::to_owned)
        };
        let list = properties.child("numPr");
        Self {
            text: TextStyle::default(),
            // Levels count from 0, and the tenth means ordinary text.
            heading: value(properties, "outlineLvl")
                .and_then(|level| level.parse::<u8>().ok())
                .filter(|level| *level < 9)
                .map(|level| level + 1),
            list: ListPlace {
                list: list.and_then(|list| value(list, "numId")),
                level: list
                    .and_then(|list| value(list, "ilvl"))
                    .and_then(|level| level.parse().ok()),
                depth: 0,
            },
            centered: value(properties, "jc").map(|align| align == "center"),
        }
    }

    pub fn over(self, base: Self) -> Self {
        Self {
            text: self.text.over(base.text),
            heading: self.heading.or(base.heading),
            list: ListPlace {
                list: self.list.list.or(base.list.list),
                level: self.list.level.or(base.list.level),
                depth: self.list.depth.max(base.list.depth),
            },
            centered: self.centered.or(base.centered),
        }
    }
}

#[derive(Default)]
pub(super) struct Styles {
    styles: HashMap<String, Style>,
    /// The style of paragraphs that name none.
    default: Option<String>,
}

struct Style {
    paragraph: ParagraphStyle,
    based_on: Option<String>,
    /// A table style that sets its first row apart.
    header_row: bool,
}

impl Styles {
    pub fn read(root: &Element) -> Self {
        let mut styles = Self::default();
        for style in root.elements().filter(|element| element.name == "style") {
            let Some(id) = style.attr("styleId") else {
                continue;
            };
            let mut paragraph = style
                .child("pPr")
                .map(ParagraphStyle::read)
                .unwrap_or_default();
            if let Some(properties) = style.child("rPr") {
                paragraph.text = read_text(properties);
            }
            let name = style
                .child("name")
                .and_then(|name| name.attr("val"))
                .unwrap_or_default()
                .to_ascii_lowercase();
            // The name says more than the outline level, which templates
            // leave out of titles.
            if let Some(level) = heading_level(&name) {
                paragraph.heading = Some(level);
            }
            paragraph.list.depth = list_depth(&name);
            if style.attr("type") == Some("paragraph") && style.flag("default") {
                styles.default = Some(id.to_owned());
            }
            styles.styles.insert(
                id.to_owned(),
                Style {
                    paragraph,
                    based_on: style
                        .child("basedOn")
                        .and_then(|base| base.attr("val"))
                        .map(str::to_owned),
                    header_row: style.elements().any(|part| {
                        part.name == "tblStylePr" && part.attr("type") == Some("firstRow")
                    }),
                },
            );
        }
        styles
    }

    /// Everything the style says, with what it is based on filled in.
    pub fn paragraph(&self, id: Option<&str>) -> ParagraphStyle {
        self.chain(id.or(self.default.as_deref()))
            .fold(ParagraphStyle::default(), |style, base| {
                style.over(base.paragraph.clone())
            })
    }

    pub fn text(&self, id: Option<&str>) -> TextStyle {
        self.chain(id).fold(TextStyle::default(), |style, base| {
            style.over(base.paragraph.text)
        })
    }

    pub fn has_header_row(&self, table_style: Option<&str>) -> bool {
        self.chain(table_style).any(|style| style.header_row)
    }

    fn chain(&self, id: Option<&str>) -> impl Iterator<Item = &Style> {
        std::iter::successors(id.and_then(|id| self.styles.get(id)), |style| {
            self.styles.get(style.based_on.as_deref()?)
        })
        .take(MAX_CHAIN)
    }
}

fn heading_level(name: &str) -> Option<u8> {
    match name {
        "title" => Some(1),
        "subtitle" => Some(2),
        _ => name
            .strip_prefix("heading ")?
            .parse()
            .ok()
            .filter(|level| (1..=9).contains(level)),
    }
}

/// Word's own styles for lists within lists run from "List Bullet 2" to "List
/// Number 5". Each one is a list by itself, and only looks nested because it
/// is indented further.
fn list_depth(name: &str) -> usize {
    name.strip_prefix("list bullet ")
        .or_else(|| name.strip_prefix("list number "))
        .and_then(|number| number.parse().ok())
        .filter(|number| (2..=5).contains(number))
        .map_or(0, |number: usize| number - 1)
}
