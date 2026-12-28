//! Zuse's mark for the icon itself, and how the pictures are drawn.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// The margin that puts the mark's edges on whole pixels in icons of 16 or 32.
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) const MARGIN: i32 = 11;

/// Zuse's mark in the text colour around it, as an SVG. `margin` is in the units
/// of the logo, which is 484 of them wide and high.
pub(crate) fn logo(margin: i32) -> String {
    let logo = include_str!("../../ui/assets/icons/zuse-logo.svg");
    let (x, y, side) = (390 - margin, 386 - margin, 484 + 2 * margin);
    logo.replacen("390 386 484 484", &format!("{x} {y} {side} {side}"), 1)
}

/// The mark in `color` on nothing.
pub(crate) fn mark(color: &str, margin: i32, px: u32) -> Option<Pixmap> {
    let mark = format!(r#"<g color="{color}">{}</g>"#, logo(margin));
    draw("0 0 24 24", &mark, px)
}

/// The square `view_box` of `shapes`, drawn `px` pixels wide.
pub(crate) fn draw(view_box: &str, shapes: &str, px: u32) -> Option<Pixmap> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{view_box}" width="{px}" height="{px}">{shapes}</svg>"#
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).ok()?;
    let mut picture = Pixmap::new(px, px)?;
    resvg::render(&tree, Transform::identity(), &mut picture.as_mut());
    Some(picture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mark_has_one_colour_clean_edges_and_nothing_behind_it() {
        const PX: u32 = 16;
        let mark = mark("#fff", MARGIN, PX).unwrap();
        let alpha = |x, y| mark.pixel(x, y).unwrap().alpha();
        let strongest = |y| (0..PX).map(|x| alpha(x, y)).max().unwrap();
        assert_eq!([0, 1, PX - 2, PX - 1].map(strongest), [0, 255, 255, 0]);
        for pixel in mark.pixels() {
            let color = [pixel.red(), pixel.green(), pixel.blue()];
            assert_eq!(color, [pixel.alpha(); 3], "white, more or less clear");
        }
    }
}
