//! The pieces every page of an Intern's panel is made of: tiles, cards of
//! rows, icon buttons, big numbers and the progress blocks. The browser's are
//! in `apps/web-solid/src/features/interns/panel-parts.tsx`.
use crate::palette::{action_fill, on_solid, rgb, tone};
use crate::tooltip::TooltipExt as _;
use gpui::{prelude::*, *};
use zuse_protocol::interns::Intern;
use zuse_protocol::presentation::intern_mascots;
pub use zuse_protocol::presentation::intern_panel::Progress;
use zuse_protocol::presentation::intern_panel::Segment;

/// How far rows sit inside their card.
pub const INSET: f32 = 14.;
/// Tiles and cards reach this far past the headings above them.
pub const OUTSET: f32 = 8.;
/// Space between tiles.
pub const GAP: f32 = 8.;
const MAX_SEGMENTS: usize = 12;

/// Ink over the panel's surface, so tiles follow every theme.
fn ink(dark: f32, light: f32) -> Hsla {
    let ink: Hsla = rgb(0xe8e9e7).into();
    tone(ink.opacity(dark), ink.opacity(light))
}
pub fn tile_fill() -> Hsla {
    ink(0.05, 0.05)
}
pub fn tile_hover() -> Hsla {
    ink(0.085, 0.085)
}
pub fn row_hover() -> Hsla {
    ink(0.05, 0.05)
}
/// Work not started yet, in the progress blocks.
fn block_fill() -> Hsla {
    ink(0.13, 0.13)
}
pub fn strong() -> Hsla {
    rgb(0xe8e9e7).into()
}
pub fn quiet() -> Hsla {
    rgb(0xa4a8a3).into()
}
pub fn faint() -> Hsla {
    rgb(0x777777).into()
}

/// The Intern's own colour and the ink that reads on it, for its stage and
/// identity card.
pub fn own_color(intern: &Intern) -> (Hsla, Hsla) {
    let avatar = intern_mascots::avatar_of(intern);
    let fill: Hsla = gpui::rgb(intern_mascots::resolve(&avatar).1.body).into();
    (fill, on_solid(fill))
}

/// A small filled icon button, used beside every heading. `path` is the
/// icon's asset.
pub fn tool(
    id: impl Into<SharedString>,
    path: &'static str,
    label: impl Into<SharedString>,
    active: bool,
) -> Stateful<Div> {
    let (id, label) = (id.into(), label.into());
    let selector = id.clone();
    let color = if active {
        on_solid(action_fill())
    } else {
        quiet()
    };
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .tip(label)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .bg(if active { action_fill() } else { tile_fill() })
        .when(!active, |d| {
            d.hover(|d| d.bg(tile_hover()))
                .focus_visible(|d| d.bg(tile_hover()))
        })
        .child(svg().path(path).size(px(15.)).flex_none().text_color(color))
}

/// A row of [`tool`]s.
pub fn tools() -> Div {
    div().flex().flex_none().gap(px(4.))
}

/// A section's name, with room for its tools after it.
pub fn heading(title: impl Into<SharedString>) -> Div {
    div()
        .min_h(px(28.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .text_size(px(13.))
        .text_color(quiet())
        .child(title.into())
}

/// A clickable tile. The caller sets its height and padding.
pub fn tile(id: impl Into<SharedString>) -> Stateful<Div> {
    tile_in(id, tile_fill(), tile_hover())
}
/// A [`tile`] in a colour of its own, where `ink` reads.
pub fn color_tile(id: impl Into<SharedString>, fill: Hsla, ink: Hsla) -> Stateful<Div> {
    tile_in(id, fill, fill.blend(ink.opacity(0.07))).text_color(ink)
}
fn tile_in(id: impl Into<SharedString>, fill: Hsla, hover: Hsla) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .tab_index(0)
        .relative()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(16.))
        .cursor_pointer()
        .bg(fill)
        .hover(move |d| d.bg(hover))
        .focus_visible(move |d| d.bg(hover))
}

/// The card a list of [`line`]s sits in.
pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .py(px(5.))
        .rounded(px(14.))
        .overflow_hidden()
        .bg(tile_fill())
}

/// One row of a [`card`]: a mark, a [`line_title`], then what is out of the
/// ordinary as [`line_note`]s.
pub fn line(id: impl Into<SharedString>) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .role(Role::Button)
        .tab_index(0)
        .w_full()
        .min_w_0()
        .h(px(36.))
        .flex_none()
        .px(px(INSET))
        .flex()
        .items_center()
        .gap(px(10.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(strong())
        .hover(|d| d.bg(row_hover()))
        .focus_visible(|d| d.bg(row_hover()))
}
pub fn line_title(text: impl IntoElement) -> Div {
    div().flex_1().min_w_0().truncate().child(text)
}
pub fn line_note(text: impl IntoElement) -> Div {
    div().flex_none().text_color(faint()).child(text)
}
/// A row's age, right-aligned in its own column.
pub fn line_age(age: String) -> Div {
    line_note(age).min_w(px(26.)).flex().justify_end()
}

/// The big number or name a page opens with.
pub fn huge(text: impl IntoElement, size: f32, line_height: f32) -> Div {
    div()
        .text_size(px(size))
        .line_height(px(line_height))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(strong())
        .child(text)
}

/// A number with what it is out of, such as "3" then "/7 done".
pub fn count(number: usize, of: Option<String>, size: f32, line_height: f32) -> Div {
    div()
        .flex()
        .items_end()
        .child(huge(number.to_string(), size, line_height))
        .children(of.map(|of| {
            huge(of, 24., 24.)
                .pb(px((line_height - 24.) * 0.27))
                .text_color(faint())
        }))
}

/// Text on the page itself, where a list would be.
pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .line_height(px(19.))
        .text_color(quiet())
        .child(text.into())
}

/// Done, under way and left, as blocks: done is solid, what is under way is
/// dotted, the rest is dark.
pub fn segments(progress: Progress) -> impl IntoElement {
    let dots = || {
        canvas(
            |_, _, _| (),
            |bounds, _, window, _| {
                const STEP: f32 = 5.5;
                const DOT: f32 = 2.4;
                let color = rgb(0x89ca21);
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let (columns, rows) = ((width / STEP) as usize, (height / STEP) as usize);
                let left = (width - columns as f32 * STEP + STEP - DOT) / 2.;
                let top = (height - rows as f32 * STEP + STEP - DOT) / 2.;
                for (x, y) in (0..columns).flat_map(|x| (0..rows).map(move |y| (x, y))) {
                    let at = bounds.origin
                        + point(px(left + x as f32 * STEP), px(top + y as f32 * STEP));
                    window.paint_quad(
                        fill(Bounds::new(at, size(px(DOT), px(DOT))), color)
                            .corner_radii(px(DOT / 2.)),
                    );
                }
            },
        )
        .size_full()
    };
    div()
        .id("intern-progress")
        .role(Role::Image)
        .aria_label(SharedString::from(format!(
            "{} of {} done, {} in progress",
            progress.done, progress.total, progress.live
        )))
        .w_full()
        .flex()
        .gap(px(4.))
        .children(progress.segments(MAX_SEGMENTS).into_iter().map(|kind| {
            let block = div().flex_1().min_w_0().h(px(22.)).rounded(px(5.));
            match kind {
                Segment::Done => block.bg(action_fill()),
                Segment::Live => block.bg(block_fill()).child(dots()),
                Segment::Rest => block.bg(block_fill()),
            }
        }))
}
