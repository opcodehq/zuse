//! Zuse's mark for the icon itself, and how the pictures are drawn.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// Zuse's mark, 24 units wide and high, in the text colour around it.
pub(crate) const LOGO: &str = include_str!("../../ui/assets/icons/zuse-logo.svg");

/// The mark in `color` on nothing, with `margin` of its units around it.
pub(crate) fn mark(color: &str, margin: f32, px: u32) -> Option<Pixmap> {
    let side = 24. + 2. * margin;
    let view_box = format!("{0} {0} {side} {side}", -margin);
    draw(&view_box, &format!(r#"<g color="{color}">{LOGO}</g>"#), px)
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
    fn the_mark_has_one_colour_and_nothing_behind_it() {
        const PX: u32 = 32;
        let mark = mark("#fff", 0., PX).unwrap();
        let alpha = |x, y| mark.pixel(x, y).unwrap().alpha();
        assert_eq!(alpha(PX / 2, PX / 5), 255);
        for i in 0..PX {
            assert_eq!([alpha(i, 0), alpha(0, i)], [0; 2], "a clear edge");
        }
        for pixel in mark.pixels() {
            let color = [pixel.red(), pixel.green(), pixel.blue()];
            assert_eq!(color, [pixel.alpha(); 3], "white, more or less clear");
        }
    }
}
