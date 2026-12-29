//! Covers the sensitive text on a terminal's screen.
//!
//! A long line takes several rows, and a key in it is only recognizable
//! whole. So the rows of a line are read together, also those that are
//! scrolled out of view.

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use zuse_viewport::privacy::Lines;

use super::{CellSnapshot, Emulator};

/// How far a line is followed. Output without line breaks can fill the whole
/// scrollback; a key is a lot shorter.
const MAX_ROWS: i32 = 64;

impl Emulator {
    /// Covers every sensitive cell of `screen`, the rows [`Emulator::lines`]
    /// gave.
    pub fn cover_sensitive(&self, screen: &mut [Vec<CellSnapshot>]) {
        let top = -(self.display_offset() as i32);
        let mut start = self.line_start(top);
        let mut lines = Lines::below(self.lines_above(start));
        while start < top + screen.len() as i32 {
            let end = self.line_end(start);
            let (texts, starts): (Vec<_>, Vec<_>) = (start..end).map(|row| self.text(row)).unzip();
            for (row, (parts, starts)) in
                (start..end).zip(lines.read_rows(&texts).iter().zip(&starts))
            {
                let on_screen = usize::try_from(row - top).ok();
                let Some(cells) = on_screen.and_then(|row| screen.get_mut(row)) else {
                    continue;
                };
                let cell_at = |byte| starts.partition_point(|start| *start < byte);
                for part in parts {
                    for cell in &mut cells[cell_at(part.range.start)..cell_at(part.range.end)] {
                        cell.cover();
                    }
                }
            }
            start = end;
        }
    }

    fn cell(&self, row: i32, col: usize) -> &Cell {
        &self.term.grid()[Line(row)][Column(col)]
    }

    /// Whether the text of a row goes on in the next one. The terminal marks
    /// the rows it wraps. A program that wraps text itself, like an editor,
    /// only leaves them full.
    fn goes_on(&self, row: i32) -> bool {
        let last = self.cell(row, self.cols() - 1);
        last.flags.contains(Flags::WRAPLINE)
            || last.c.is_ascii_graphic() && self.cell(row + 1, 0).c.is_ascii_graphic()
    }

    /// The first row of the line that `row` is part of.
    fn line_start(&self, row: i32) -> i32 {
        let first = self.term.topmost_line().0.max(row - MAX_ROWS);
        let mut above = (first..row).rev();
        above
            .find(|row| !self.goes_on(*row))
            .map_or(first, |row| row + 1)
    }

    /// The row after the line that starts at `row`.
    fn line_end(&self, row: i32) -> i32 {
        let last = self.term.bottommost_line().0.min(row + MAX_ROWS);
        (row..last).find(|row| !self.goes_on(*row)).unwrap_or(last) + 1
    }

    /// The lines above `row`, nearest first.
    fn lines_above(&self, mut row: i32) -> impl Iterator<Item = String> + '_ {
        std::iter::from_fn(move || {
            let end = row;
            (end > self.term.topmost_line().0).then(|| {
                row = self.line_start(end - 1);
                (row..end).map(|row| self.text(row).0).collect()
            })
        })
    }

    /// The text of a row, and where in it the character of each cell starts.
    fn text(&self, row: i32) -> (String, Vec<usize>) {
        let mut text = String::new();
        let mut starts: Vec<usize> = Vec::with_capacity(self.cols());
        for col in 0..self.cols() {
            let cell = self.cell(row, col);
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                // The second half of the character before it.
                starts.push(starts.last().copied().unwrap_or_default());
                continue;
            }
            starts.push(text.len());
            if !cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                text.push(cell.c);
            }
        }
        (text, starts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not a key anybody gave out, and too regular to look like one here.
    const KEY: &str = "sk-proj-0123456789abcdefghij0123456789";

    /// The screen after `output`, with `█` for each covered cell.
    fn screen(emulator: &mut Emulator, output: &str) -> Vec<String> {
        emulator.feed(output.replace('\n', "\r\n").as_bytes());
        shown(emulator)
    }

    fn shown(emulator: &Emulator) -> Vec<String> {
        let mut rows = emulator.lines();
        emulator.cover_sensitive(&mut rows);
        let shown = |cell: &CellSnapshot| if cell.covered { '█' } else { cell.ch };
        rows.iter()
            .map(|row| {
                let cells = row.iter().filter(|cell| !cell.wide_spacer);
                cells.map(shown).collect::<String>().trim_end().to_owned()
            })
            .collect()
    }

    #[test]
    fn a_line_is_covered_where_it_is_sensitive() {
        let mut terminal = Emulator::new(60, 3);
        assert_eq!(
            screen(
                &mut terminal,
                &format!("$ echo {KEY} | wc\n漢字 jane@example.com\n$")
            ),
            [
                format!("$ echo {} | wc", "█".repeat(KEY.len())),
                format!("漢字 {}", "█".repeat(16)),
                "$".to_owned(),
            ]
        );
    }

    #[test]
    fn a_wrapped_key_is_covered_on_every_row() {
        let mut terminal = Emulator::new(20, 4);
        assert_eq!(
            screen(&mut terminal, &format!("export A={KEY}\nnext")),
            [
                format!("export A={}", "█".repeat(11)),
                "█".repeat(20),
                "█".repeat(7),
                "next".to_owned(),
            ]
        );
    }

    #[test]
    fn a_key_wrapped_by_the_program_is_covered_too() {
        let (first, rest) = KEY.split_at(20);
        let mut terminal = Emulator::new(20, 3);
        // Moves the cursor to each row instead of writing past the last cell.
        let output = format!("\x1b[1;1H{first}\x1b[2;1H{rest}\x1b[3;1Hdone");
        assert_eq!(
            screen(&mut terminal, &output),
            ["█".repeat(20), "█".repeat(18), "done".to_owned()]
        );
    }

    #[test]
    fn what_is_scrolled_out_of_view_still_counts() {
        let mut terminal = Emulator::new(20, 2);
        let key = "bm90IGEga2V5".repeat(4);
        let output =
            format!("{KEY}\n-----BEGIN PRIVATE KEY-----\n{key}\n-----END PRIVATE KEY-----\n$");
        screen(&mut terminal, &output);
        // Rows: the key's two, the marker's two, the private key's three.
        let mut scrolled_to = |rows_above: usize| {
            terminal.scroll_to_offset(terminal.history_lines() - rows_above);
            shown(&terminal)
        };
        assert_eq!(
            scrolled_to(1),
            ["█".repeat(18), "-----BEGIN PRIVATE K".into()]
        );
        assert_eq!(scrolled_to(5), ["█".repeat(20), "█".repeat(8)]);
        assert_eq!(
            scrolled_to(6),
            ["█".repeat(8), "-----END PRIVATE KEY".into()]
        );
    }
}
