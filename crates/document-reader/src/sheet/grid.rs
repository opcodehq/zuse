//! The rows and columns of one sheet.
use super::{
    Align, Cell, Column, Row, Sheet, Workbook, cell_text, format::general, string, styles::Style,
};
use crate::{
    numerals::{column_index, column_name},
    xml::Element,
};
use std::sync::Arc;

/// Enough to look through a file. What lies beyond is for the program that
/// made it.
const MAX_ROWS: usize = 10_000;
const MAX_COLUMNS: usize = 256;
const MAX_CELLS: usize = 500_000;

/// How wide a column is, in characters: as programs make them, up to where a
/// long text would push the others out of sight, and at most.
const USUAL_WIDTH: f32 = 8.43;
const LONG_WIDTH: usize = 40;
const MAX_WIDTH: f32 = 255.0;

/// What a sheet says about a column, and how long the numbers seen in it are.
#[derive(Clone, Default)]
struct Look {
    hidden: bool,
    width: Option<f32>,
    longest_number: usize,
}

impl Look {
    /// Wide enough for every number, since part of one reads as another.
    fn width(&self) -> f32 {
        if self.hidden {
            return 0.0;
        }
        let width = self.width.unwrap_or(USUAL_WIDTH);
        width.max(self.longest_number as f32)
    }
}

pub(super) struct Grid<'a> {
    workbook: &'a Workbook,
    looks: Vec<Look>,
    rows: Vec<Row>,
    next_row: usize,
    cells: usize,
    pub truncated: bool,
}

impl<'a> Grid<'a> {
    pub fn new(workbook: &'a Workbook) -> Self {
        Self {
            workbook,
            looks: vec![Look::default(); MAX_COLUMNS],
            rows: Vec::new(),
            next_row: 1,
            cells: 0,
            truncated: false,
        }
    }

    /// Reads a `col`, which describes a range of columns. They come before
    /// the rows.
    pub fn column(&mut self, col: &Element) {
        let number = |name| col.attr(name)?.parse::<usize>().ok();
        let (Some(first @ 1..), Some(last)) = (number("min"), number("max")) else {
            return;
        };
        let width = col
            .attr("width")
            .and_then(|width| width.parse::<f32>().ok())
            .filter(|width| *width > 0.0)
            .map(|width| width.min(MAX_WIDTH));
        for look in self.looks.iter_mut().take(last).skip(first - 1) {
            look.hidden = col.flag("hidden");
            look.width = width;
        }
    }

    /// Adds a `row`. False once nothing more can be added.
    pub fn row(&mut self, row: &Element) -> bool {
        let number = row
            .attr("r")
            .and_then(|number| number.parse().ok())
            .filter(|number| *number >= self.next_row)
            .unwrap_or(self.next_row);
        // The file leaves out rows that are empty.
        while self.next_row < number && self.rows.len() < MAX_ROWS {
            self.rows.push(Row {
                number: self.next_row,
                cells: Vec::new(),
            });
            self.next_row += 1;
        }
        self.next_row = number.saturating_add(1);
        if row.flag("hidden") {
            return true;
        }
        let cells = self.row_cells(row);
        let is_full = self.rows.len() >= MAX_ROWS || self.cells >= MAX_CELLS;
        if is_full {
            // From here on it only matters whether something is left out.
            self.truncated |= !cells.is_empty();
        } else {
            self.cells += cells.len();
            self.rows.push(Row { number, cells });
        }
        !(is_full && self.truncated)
    }

    /// The cells of a row that show something, from left to right.
    fn row_cells(&mut self, row: &Element) -> Vec<Cell> {
        let mut cells = Vec::new();
        let mut next = 0;
        for cell in row.elements().filter(|element| element.name == "c") {
            let column = cell.attr("r").and_then(column_index).unwrap_or(next);
            next = column + 1;
            let style = cell.attr("s").map_or(Some(0), |style| style.parse().ok());
            let style = style.and_then(|style| self.workbook.styles.get(style));
            let Some((text, align)) = show(self.workbook, cell, style) else {
                continue;
            };
            let Some(look) = self.looks.get_mut(column) else {
                self.truncated = true;
                continue;
            };
            if look.hidden {
                continue;
            }
            if align == Align::Right {
                look.longest_number = look.longest_number.max(length(&text));
            }
            cells.push(Cell {
                column,
                span: 1,
                text,
                align: style.and_then(|style| style.align).unwrap_or(align),
            });
        }
        cells.sort_by_key(|cell| cell.column);
        cells.dedup_by_key(|cell| cell.column);
        cells
    }

    /// Reads a `mergeCell`, which makes one cell out of a range. They come
    /// after the rows.
    pub fn merge(&mut self, merged: &Element) {
        let Some((row, first, last)) = merged.attr("ref").and_then(range) else {
            return;
        };
        let Ok(row) = self.rows.binary_search_by_key(&row, |row| row.number) else {
            return;
        };
        let cells = &mut self.rows[row].cells;
        if let Ok(cell) = cells.binary_search_by_key(&first, |cell| cell.column) {
            cells[cell].span = last.saturating_sub(first) + 1;
        }
    }

    pub fn finish(mut self) -> Sheet {
        while self.rows.last().is_some_and(|row| row.cells.is_empty()) {
            self.rows.pop();
        }
        let last_cells = self.rows.iter().filter_map(|row| row.cells.last());
        let used = last_cells.map(|cell| cell.column + 1).max().unwrap_or(0);
        let mut columns = Vec::new();
        let mut places = Vec::new();
        for ((index, look), width) in self.looks.iter().enumerate().zip(self.widths(used)) {
            places.push(columns.len());
            if !look.hidden {
                columns.push(Column {
                    name: column_name(index),
                    width,
                });
            }
        }
        places.push(columns.len());
        for cell in self.rows.iter_mut().flat_map(|row| &mut row.cells) {
            let end = (cell.column + cell.span).min(used);
            cell.span = places[end] - places[cell.column];
            cell.column = places[cell.column];
        }
        Sheet {
            columns,
            rows: self.rows,
            truncated: self.truncated,
        }
    }

    /// How wide the columns up to `used` are. One without a width of its own
    /// is made wide enough for its texts.
    fn widths(&self, used: usize) -> Vec<f32> {
        let mut widths: Vec<f32> = self.looks[..used].iter().map(Look::width).collect();
        // Titles run on over more columns, whose widths have to be known.
        for titles in [false, true] {
            for row in &self.rows {
                for cell in &row.cells {
                    let start = cell.column + 1;
                    let end = if row.cells.len() == 1 && cell.align == Align::Left {
                        used
                    } else {
                        (cell.column + cell.span).min(used)
                    };
                    if (end > start) == titles && self.looks[cell.column].width.is_none() {
                        let room: f32 = widths[start..end].iter().sum();
                        let own = &mut widths[cell.column];
                        *own = own.max(length(&cell.text) as f32 - room);
                    }
                }
            }
        }
        widths
    }
}

/// The row a range such as `A1:C2` starts in, and its first and last column.
fn range(range: &str) -> Option<(usize, usize, usize)> {
    let (first, last) = range.split_once(':')?;
    let row = first.trim_start_matches(|letter: char| letter.is_ascii_alphabetic());
    Some((row.parse().ok()?, column_index(first)?, column_index(last)?))
}

/// How long a text is, as far as that makes its column wider.
fn length(text: &str) -> usize {
    text.chars().take(LONG_WIDTH).count()
}

/// What a cell shows, or `None` when it is empty, and the side that such a
/// value stands on: numbers on the right.
fn show(workbook: &Workbook, cell: &Element, style: Option<&Style>) -> Option<(Arc<str>, Align)> {
    let value = cell.child("v").map(Element::text).unwrap_or_default();
    let (text, align) = match cell.attr("t") {
        Some("s") => {
            // A string past the limit is there, but wasn't read.
            let string = workbook.strings.get(value.trim().parse::<usize>().ok()?);
            (string.cloned().unwrap_or_else(|| "…".into()), Align::Left)
        }
        Some("inlineStr") => (cell_text(string(cell.child("is")?)), Align::Left),
        Some("b") => match value.trim() {
            "0" => ("FALSE".into(), Align::Center),
            _ => ("TRUE".into(), Align::Center),
        },
        Some("e") => (cell_text(value), Align::Center),
        Some("n") | None if !value.trim().is_empty() => match value.trim().parse::<f64>() {
            Ok(number) if number.is_finite() => {
                let text = style.map_or_else(
                    || general(number),
                    |style| style.format.show(number, workbook.from_1904),
                );
                (cell_text(text), Align::Right)
            }
            _ => (cell_text(value), Align::Left),
        },
        // A formula whose result was never worked out.
        Some("n") | None => {
            let formula = cell.child("f")?.text();
            if formula.is_empty() {
                return None;
            }
            (cell_text(format!("={formula}")), Align::Left)
        }
        Some(_) => (cell_text(value), Align::Left),
    };
    (!text.trim().is_empty()).then_some((text, align))
}
