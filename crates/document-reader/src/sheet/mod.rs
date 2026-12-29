//! Spreadsheets: every sheet as a grid of what its cells show.
//!
//! Formulas have the result that was stored with them; nothing is worked out
//! here. Charts, pictures, comments and colors are left out.
mod date;
mod format;
mod grid;
mod styles;
#[cfg(test)]
mod tests;

use crate::{
    Error, Result,
    blocks::cut,
    package::Package,
    xml::{Element, XmlStream},
};
use grid::Grid;
use std::sync::Arc;
use styles::Styles;

/// Far more sheets than anyone looks through by their tabs.
const MAX_SHEETS: usize = 500;
/// The most different texts kept for all sheets together.
const MAX_STRINGS: usize = 1_000_000;
/// The longest text of one cell, which shows as a single line.
const MAX_CELL_TEXT: usize = 2_000;

/// A spreadsheet file.
pub struct Workbook {
    package: Package,
    sheets: Vec<SheetPart>,
    /// The texts cells refer to by number.
    strings: Vec<Arc<str>>,
    styles: Styles,
    /// Counts days from 1904, as files that began on an old Mac do.
    from_1904: bool,
}

struct SheetPart {
    name: String,
    part: String,
}

/// What one sheet shows. Rows and columns the author hid are left out.
#[derive(Debug)]
pub struct Sheet {
    /// Up to the last one with something in it.
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// There is more in the sheet than this.
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Column {
    /// The letters above it.
    pub name: String,
    /// How many characters fit in it.
    pub width: f32,
}

#[derive(Debug)]
pub struct Row {
    /// The number beside it.
    pub number: usize,
    /// Only the cells that show something, from left to right.
    pub cells: Vec<Cell>,
}

#[derive(Debug)]
pub struct Cell {
    /// Its place in [`Sheet::columns`].
    pub column: usize,
    /// How many columns it covers: more than one where cells are merged.
    pub span: usize,
    pub text: Arc<str>,
    pub align: Align,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

impl Workbook {
    pub(crate) fn open(package: Package) -> Result<Self> {
        let main = package.main_part()?;
        let links = package.relationships(&main)?;
        let root = package.xml(&main)?;
        let sheets: Vec<SheetPart> = root
            .child("sheets")
            .into_iter()
            .flat_map(Element::elements)
            .filter(|sheet| !matches!(sheet.attr("state"), Some("hidden" | "veryHidden")))
            .filter_map(|sheet| {
                let id = sheet.attr("id")?;
                // A chart can have a tab of its own.
                links.kind(id).filter(|kind| *kind == "worksheet")?;
                Some(SheetPart {
                    name: sheet.attr("name").unwrap_or_default().to_owned(),
                    part: links.part(id)?.to_owned(),
                })
            })
            .take(MAX_SHEETS)
            .collect();
        if sheets.is_empty() {
            return Err(Error::damaged("no sheets"));
        }
        let strings = links.first("sharedStrings");
        let styles = links.first("styles");
        Ok(Self {
            strings: strings
                .map(|part| read_strings(&package, part))
                .transpose()?
                .unwrap_or_default(),
            styles: styles
                .map(|part| Styles::read(&package, part))
                .transpose()?
                .unwrap_or_default(),
            from_1904: root
                .child("workbookPr")
                .is_some_and(|properties| properties.flag("date1904")),
            sheets,
            package,
        })
    }

    /// Always at least one.
    pub fn sheet_names(&self) -> impl Iterator<Item = &str> {
        self.sheets.iter().map(|sheet| sheet.name.as_str())
    }

    pub fn sheet(&self, index: usize) -> Result<Sheet> {
        let mut package = self.package.clone();
        let mut xml = XmlStream::new(package.stream(&self.sheets[index].part)?);
        let mut grid = Grid::new(self);
        let mut read = || -> Result<()> {
            while let Some(tag) = xml.next_tag()? {
                if tag.name == "col" {
                    grid.column(&tag);
                } else if tag.name == "mergeCell" {
                    grid.merge(&tag);
                } else if tag.name == "row" && !grid.row(&xml.read(tag)?) {
                    break;
                }
            }
            Ok(())
        };
        match read() {
            Err(Error::TooLarge) => grid.truncated = true,
            result => result?,
        }
        Ok(grid.finish())
    }
}

fn read_strings(package: &Package, part: &str) -> Result<Vec<Arc<str>>> {
    let mut package = package.clone();
    let mut xml = XmlStream::new(package.stream(part)?);
    let mut strings = Vec::new();
    let mut read = || -> Result<()> {
        while strings.len() < MAX_STRINGS
            && let Some(tag) = xml.next_tag()?
        {
            if tag.name == "si" {
                strings.push(cell_text(string(&xml.read(tag)?)));
            }
        }
        Ok(())
    };
    match read() {
        // They are in the order cells use them, so the ones shown first are
        // here.
        Ok(()) | Err(Error::TooLarge) => Ok(strings),
        Err(error) => Err(error),
    }
}

/// The text in a shared or inline string, without the reading aid Japanese
/// files store beside it.
fn string(element: &Element) -> String {
    let mut text = String::new();
    for child in element.elements() {
        match child.name.as_str() {
            "t" => text.push_str(&child.text()),
            "r" => text.push_str(&string(child)),
            _ => {}
        }
    }
    text
}

fn cell_text(text: String) -> Arc<str> {
    // A carriage return, which XML has no way to write.
    cut(text.replace("_x000D_", ""), MAX_CELL_TEXT).into()
}
