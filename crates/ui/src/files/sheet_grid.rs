//! One sheet of a spreadsheet: cells that scroll both ways, under the letters
//! of their columns and beside the numbers of their rows.
use super::preview::FileEditorTooltip;
use crate::{popover, theme::Theme, typography};
use gpui::{
    AnyElement, Bounds, Context, Div, DragMoveEvent, Empty, Font, Hsla,
    ListHorizontalSizingBehavior, MouseButton, Pixels, Point, Render, ScrollHandle, SharedString,
    TextRun, UniformListScrollHandle, Window, canvas, div, fill, point, prelude::*, px, size,
};
use std::{ops::Range, rc::Rc};
use zuse_document_reader::{Align, Cell, Sheet};
use zuse_viewport::privacy::SensitiveText;

const ROW_HEIGHT: f32 = 26.0;
const HEADER_HEIGHT: f32 = 24.0;
const CELL_PADDING: f32 = 6.0;
/// How far an arrow key scrolls sideways.
const KEY_STEP: f32 = 80.0;
/// How much of a long text is drawn in its cell, and when pointed at.
const MAX_SHOWN: usize = 400;
const MAX_TOOLTIP: usize = 800;
const TRUNCATED: &str =
    "This sheet is too large to show in full. Open the file in another app to see the rest.";

#[derive(Default)]
pub(super) struct SheetGrid {
    sheet: Option<Rc<Sheet>>,
    scroll: UniformListScrollHandle,
    /// Where the cells were drawn last.
    bounds: Bounds<Pixels>,
    vertical: popover::MenuScrollbarState,
    horizontal: popover::HorizontalScrollbarState,
}

impl popover::ScrollRailHost for SheetGrid {
    fn rail_bar(&mut self) -> &mut popover::MenuScrollbarState {
        &mut self.vertical
    }
    fn rail_scroll(&self) -> Option<ScrollHandle> {
        Some(self.handle())
    }
}

/// Where the columns are in this frame, from the left edge of the first.
struct Columns {
    /// The left edge of each, and the right edge of the last.
    edges: Vec<f32>,
    /// The ones in view.
    visible: Range<usize>,
}

impl Columns {
    fn left(&self, column: usize) -> f32 {
        self.edges[column]
    }

    fn width(&self, column: usize) -> f32 {
        self.edges[column + 1] - self.edges[column]
    }

    fn end(&self) -> f32 {
        self.edges[self.edges.len() - 1]
    }
}

/// The type cells are set in.
struct Type {
    font: Font,
    size: Pixels,
    /// The width of a digit, which columns are measured in.
    digit: f32,
}

impl Type {
    fn new(theme: &Theme, window: &Window) -> Self {
        let font = gpui::font(theme.font_sans.clone());
        let size = typography::text_sm().to_pixels(window.rem_size());
        let system = window.text_system();
        let digit = system
            .ch_advance(system.resolve_font(&font), size)
            .unwrap_or(size * 0.6);
        Self {
            font,
            size,
            digit: f32::from(digit),
        }
    }

    /// How wide `text` is on one line.
    fn width(&self, text: &SharedString, window: &Window) -> f32 {
        let run = TextRun {
            len: text.len(),
            font: self.font.clone(),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.clone(), self.size, &[run], None);
        f32::from(line.width()).ceil()
    }
}

impl SheetGrid {
    /// Shows `sheet` at the place the last one was scrolled to.
    pub fn show(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        self.sheet = Some(Rc::new(sheet));
        cx.notify();
    }

    pub fn clear(&mut self) {
        self.sheet = None;
    }

    pub fn scroll_to_start(&mut self) {
        self.handle().set_offset(Point::default());
    }

    #[cfg(test)]
    pub fn offset(&self) -> Point<Pixels> {
        self.handle().offset()
    }

    fn handle(&self) -> ScrollHandle {
        self.scroll.0.borrow().base_handle.clone()
    }

    /// How far the cells are scrolled to the right and down. The list keeps an
    /// offset past the end until it is drawn.
    fn scrolled(&self) -> (f32, f32) {
        let handle = self.handle();
        let (offset, end) = (handle.offset(), handle.max_offset());
        let within =
            |offset: Pixels, end: Pixels| f32::from(-offset).clamp(0.0, f32::from(end).max(0.0));
        (within(offset.x, end.x), within(offset.y, end.y))
    }

    /// Scrolls the way `key` says. False when it isn't a key for that.
    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let handle = self.handle();
        let page = f32::from(self.bounds.size.height) - ROW_HEIGHT;
        let (x, y) = match key {
            "up" => (0.0, -ROW_HEIGHT),
            "down" => (0.0, ROW_HEIGHT),
            "left" => (-KEY_STEP, 0.0),
            "right" => (KEY_STEP, 0.0),
            "pageup" => (0.0, -page),
            "pagedown" => (0.0, page),
            "home" => (0.0, f32::MIN),
            "end" => (0.0, f32::MAX),
            _ => return false,
        };
        let (offset, end) = (handle.offset(), handle.max_offset());
        handle.set_offset(point(
            (offset.x - px(x)).clamp(-end.x, px(0.0)),
            (offset.y - px(y)).clamp(-end.y, px(0.0)),
        ));
        cx.notify();
        true
    }

    fn render_row(
        &self,
        sheet: &Sheet,
        index: usize,
        columns: &Columns,
        text: &Type,
        theme: &Theme,
        window: &Window,
    ) -> AnyElement {
        let cells = &sheet.rows[index].cells;
        // The cell before the ones in view may run on into them.
        let first = cells
            .partition_point(|cell| cell.column <= columns.visible.start)
            .saturating_sub(1);
        let mut row = div()
            .id(("sheet-row", index))
            .relative()
            .w(px(columns.end()))
            .h(px(ROW_HEIGHT))
            .border_b_1()
            .border_color(line_color());
        let mut lines: Vec<f32> = columns
            .visible
            .clone()
            .map(|c| columns.edges[c + 1])
            .collect();
        for (offset, cell) in cells[first..].iter().enumerate() {
            if cell.column >= columns.visible.end {
                break;
            }
            let left = columns.left(cell.column);
            let next = cells.get(first + offset + 1);
            let room = next.map_or(columns.end(), |next| columns.left(next.column)) - left;
            let shown = one_line(&cell.text);
            let needed = text.width(&shown, window) + 2.0 * CELL_PADDING;
            let width = match cell.align {
                // Text runs on over the empty cells after it.
                Align::Left => needed.max(columns.width(cell.column)).min(room),
                Align::Center | Align::Right => columns.width(cell.column),
            };
            lines.retain(|line| *line <= left || *line >= left + width);
            let is_cut = needed > width || shown.as_ref() != cell.text.as_ref();
            row = row.child(render_cell(cell, shown, left, width, is_cut));
        }
        row.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for line in lines {
                        let origin = point(bounds.left() + px(line - 1.0), bounds.top());
                        let line = Bounds::new(origin, size(px(1.0), bounds.size.height));
                        window.paint_quad(fill(line, line_color()));
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
        .text_color(theme.text)
        .into_any_element()
    }

    fn render_cells(
        &mut self,
        sheet: Rc<Sheet>,
        columns: Rc<Columns>,
        text: Type,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entity = cx.weak_entity();
        let rail = popover::rail(self, "sheet-scrollbar", theme, cx);
        div()
            .id("sheet-cells")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .on_hover(cx.listener(|grid, hovered: &bool, _, cx| {
                if grid.horizontal.set_viewport_hovered(*hovered) {
                    cx.notify();
                }
            }))
            .child(
                gpui::uniform_list(
                    "sheet-rows",
                    sheet.rows.len(),
                    cx.processor(move |grid, range: Range<usize>, window, cx| {
                        let theme = Theme::of(cx);
                        range
                            .map(|row| grid.render_row(&sheet, row, &columns, &text, theme, window))
                            .collect::<Vec<_>>()
                    }),
                )
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                .size_full()
                .track_scroll(&self.scroll),
            )
            // Which rows and columns are drawn follows from the size.
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ = entity.update(cx, |grid, cx| {
                            if grid.bounds != bounds {
                                grid.bounds = bounds;
                                cx.notify();
                            }
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .children(rail)
            .children(self.horizontal_rail(theme, cx))
            .into_any_element()
    }

    fn horizontal_rail(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let metrics = self.horizontal.metrics(&self.handle())?;
        if !self.horizontal.visible() {
            return None;
        }
        let release =
            |grid: &mut Self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
                grid.horizontal.end_press();
                cx.notify();
            };
        Some(
            div()
                .id("sheet-horizontal-scrollbar")
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(popover::MENU_SCROLLBAR_HIT_WIDTH))
                .occlude()
                .on_hover(cx.listener(|grid, hovered: &bool, _, cx| {
                    if grid.horizontal.set_bar_hovered(*hovered) {
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|grid, event: &gpui::MouseDownEvent, _, cx| {
                        let handle = grid.handle();
                        if grid.horizontal.begin_press(&handle, event.position.x) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }),
                )
                .on_drag(HorizontalDrag, |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| HorizontalDrag)
                })
                .on_drag_move(
                    cx.listener(|grid, event: &DragMoveEvent<HorizontalDrag>, _, cx| {
                        let handle = grid.handle();
                        if grid.horizontal.drag_to(&handle, event.event.position.x) {
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_up(MouseButton::Left, cx.listener(release))
                .on_mouse_up_out(MouseButton::Left, cx.listener(release))
                .child(metrics.thumb(self.horizontal.active(), theme))
                .into_any_element(),
        )
    }
}

impl Render for SheetGrid {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        let theme = &theme;
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme.font_sans.clone())
            .text_size(typography::text_sm());
        let Some(sheet) = self.sheet.clone().filter(|sheet| !sheet.rows.is_empty()) else {
            return root
                .items_center()
                .justify_center()
                .text_color(theme.text_muted)
                .child("This sheet is empty.");
        };
        let (left, top) = self.scrolled();
        let right = left + f32::from(self.bounds.size.width);
        let bottom = top + f32::from(self.bounds.size.height);
        let text = Type::new(theme, window);
        let columns = Rc::new(columns(&sheet, text.digit, left..right));
        let last_number = sheet.rows.last().map_or(1, |row| row.number);
        let margin = text.digit * last_number.to_string().len().max(2) as f32 + 16.0;
        root.when(sheet.truncated, |el| {
            el.child(
                div()
                    .flex_none()
                    .px(px(16.0))
                    .pb(px(8.0))
                    .text_color(theme.warning_muted)
                    .child(TRUNCATED),
            )
        })
        .child(letters(&sheet, &columns, left, margin, theme))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(numbers(&sheet, top..bottom, margin, theme))
                .child(self.render_cells(sheet, columns, text, theme, cx)),
        )
    }
}

/// The names of the columns, in a row that starts after the margin.
fn letters(sheet: &Sheet, columns: &Columns, left: f32, margin: f32, theme: &Theme) -> Div {
    let names = columns.visible.clone().map(|column| {
        div()
            .absolute()
            .left(px(columns.left(column) - left))
            .w(px(columns.width(column)))
            .h_full()
            .border_r_1()
            .border_color(line_color())
            .flex()
            .items_center()
            .justify_center()
            .child(sheet.columns[column].name.clone())
    });
    div()
        .flex_none()
        .h(px(HEADER_HEIGHT))
        .flex()
        .border_t_1()
        .border_b_1()
        .border_color(theme.border)
        .text_size(typography::text_xs())
        .text_color(theme.text_faint)
        .child(
            div()
                .flex_none()
                .w(px(margin))
                .border_r_1()
                .border_color(theme.border),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .children(names.collect::<Vec<_>>()),
        )
}

/// The numbers of the rows in `view`, in the margin.
fn numbers(sheet: &Sheet, view: Range<f32>, margin: f32, theme: &Theme) -> Div {
    let first = (view.start / ROW_HEIGHT) as usize;
    let after = (view.end / ROW_HEIGHT).ceil() as usize;
    let numbers = (first..after.min(sheet.rows.len())).map(|row| {
        div()
            .absolute()
            .top(px(row as f32 * ROW_HEIGHT - view.start))
            .w_full()
            .h(px(ROW_HEIGHT))
            .border_b_1()
            .border_color(line_color())
            .flex()
            .items_center()
            .justify_end()
            .pr(px(8.0))
            .child(sheet.rows[row].number.to_string())
    });
    div()
        .relative()
        .flex_none()
        .w(px(margin))
        .h_full()
        .overflow_hidden()
        .border_r_1()
        .border_color(theme.border)
        .text_size(typography::text_xs())
        .text_color(theme.text_faint)
        .children(numbers.collect::<Vec<_>>())
}

/// Dragged while the horizontal scrollbar is, and never seen.
#[derive(Clone)]
struct HorizontalDrag;

impl Render for HorizontalDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

fn line_color() -> Hsla {
    crate::theme::hairline(0.07)
}

fn columns(sheet: &Sheet, digit: f32, view: Range<f32>) -> Columns {
    let mut edges = vec![0.0];
    let mut end = 0.0;
    for column in &sheet.columns {
        end += (column.width * digit + 2.0 * CELL_PADDING).round();
        edges.push(end);
    }
    let first = edges.partition_point(|edge| *edge <= view.start);
    let after = edges.partition_point(|edge| *edge < view.end);
    let visible = first.saturating_sub(1)..after.min(sheet.columns.len());
    Columns { edges, visible }
}

fn render_cell(
    cell: &Cell,
    shown: SharedString,
    left: f32,
    width: f32,
    is_cut: bool,
) -> AnyElement {
    let text = div().w_full().truncate().child(SensitiveText::new(shown));
    div()
        .id(("sheet-cell", cell.column))
        .absolute()
        .left(px(left))
        .w(px(width))
        .h_full()
        .px(px(CELL_PADDING))
        .flex()
        .items_center()
        .child(match cell.align {
            Align::Left => text,
            Align::Center => text.text_center(),
            Align::Right => text.text_right(),
        })
        .when(is_cut, |el| {
            let text: SharedString = first_part(&cell.text, MAX_TOOLTIP).to_owned().into();
            el.tooltip(move |_, cx| cx.new(|_| FileEditorTooltip { text: text.clone() }).into())
        })
        .into_any_element()
}

/// The text of a cell as it is drawn: without line breaks, and no more of it
/// than fits on a screen.
fn one_line(text: &str) -> SharedString {
    first_part(text, MAX_SHOWN)
        .replace(['\n', '\r'], " ")
        .into()
}

fn first_part(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use zuse_document_reader::Column;

    fn sheet(widths: &[f32]) -> Sheet {
        let columns = widths.iter().map(|width| Column {
            name: "A".into(),
            width: *width,
        });
        Sheet {
            columns: columns.collect(),
            rows: Vec::new(),
            truncated: false,
        }
    }

    #[test]
    fn only_the_columns_in_view_are_drawn() {
        // At 10 pixels a digit: 0 to 112, to 324, to 336 and to 348.
        let sheet = sheet(&[10.0, 20.0, 0.0, 0.0]);
        let visible = |view: Range<f32>| columns(&sheet, 10.0, view).visible;
        assert_eq!(
            columns(&sheet, 10.0, 0.0..1.0).edges,
            [0.0, 112.0, 324.0, 336.0, 348.0]
        );
        assert_eq!(visible(0.0..100.0), 0..1);
        assert_eq!(visible(0.0..112.0), 0..1);
        assert_eq!(visible(111.0..113.0), 0..2);
        assert_eq!(visible(112.0..325.0), 1..3);
        assert_eq!(visible(330.0..9_000.0), 2..4);
        assert_eq!(visible(0.0..0.0), 0..0);
    }

    #[test]
    fn a_cell_draws_one_line_of_its_text() {
        assert_eq!(one_line("a\nb").as_ref(), "a b");
        assert_eq!(one_line(&"é".repeat(1_000)).len(), MAX_SHOWN);
    }
}
