//! The pictures: Zuse's mark for the icon itself and the Interns' faces for the
//! menu. Each is an SVG drawn at the size a platform asks for.

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use zuse_protocol::interns::avatar_image_ok;
use zuse_protocol::presentation::intern_mascots::{self, Act, Layer, MascotStyle, SIDE};

use crate::menu::Face;

/// Zuse's mark, 24 units wide and high, in the text colour around it. Windows
/// has the program's own icon instead.
#[cfg(any(not(windows), test))]
const LOGO: &str = include_str!("../../ui/assets/icons/zuse-logo.svg");

/// Zuse's mark in black on nothing, for the menu bar to tint.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn mark(px: u32) -> Option<Pixmap> {
    draw("-3.8 -3.8 31.6 31.6", LOGO, px)
}

/// Zuse's mark in white on its black tile, which can be told from a light panel
/// and from a dark one.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn tile(px: u32) -> Option<Pixmap> {
    let tile = r#"<rect x="-5" y="-5" width="34" height="34" rx="7.5"/>"#;
    draw(
        "-5 -5 34 34",
        &format!(r##"{tile}<g color="#fff">{LOGO}</g>"##),
        px,
    )
}

/// An Intern as the rest of the app shows it: the user's picture for it with
/// round corners, or its mascot.
pub(crate) fn face(face: &Face, px: u32) -> Option<Pixmap> {
    if let Some(url) = face.picture.as_deref().filter(|url| avatar_image_ok(url)) {
        let picture = format!(
            r#"<clipPath id="corners"><rect width="100" height="100" rx="22"/></clipPath>
            <image width="100" height="100" preserveAspectRatio="xMidYMid slice"
                clip-path="url(#corners)" href="{url}"/>"#
        );
        return draw("0 0 100 100", &picture, px);
    }
    let (mascot, color) = intern_mascots::resolve(&face.avatar);
    let pose = intern_mascots::still_pose(mascot, Act::from(face.mood));
    let layers = intern_mascots::draw(&pose, color.body);
    let layers: Vec<_> = match face.style {
        MascotStyle::Flat => layers,
        MascotStyle::Solid => layers.into_iter().flat_map(Layer::shaded).collect(),
    };
    let paths: String = layers
        .iter()
        .map(|layer| {
            let (outline, color, alpha) = (layer.svg(), layer.color, layer.alpha);
            format!(r##"<path d="{outline}" fill="#{color:06x}" fill-opacity="{alpha}"/>"##)
        })
        .collect();
    draw(&format!("{0} {0} {SIDE} {SIDE}", -SIDE / 2.), &paths, px)
}

/// The square `view_box` of `shapes`, drawn `px` pixels wide.
fn draw(view_box: &str, shapes: &str, px: u32) -> Option<Pixmap> {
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
    use std::sync::Arc;

    use zuse_protocol::presentation::intern_mascots::Mood;

    use super::*;

    const PX: u32 = 36;

    /// The colour at a place given in parts of the width and height.
    fn at(picture: &Pixmap, x: f32, y: f32) -> [u8; 4] {
        let place = |part: f32| (part * PX as f32) as u32;
        let color = picture.pixel(place(x), place(y)).unwrap().demultiply();
        [color.red(), color.green(), color.blue(), color.alpha()]
    }

    fn intern(style: MascotStyle, picture: Option<&str>) -> Face {
        Face {
            avatar: intern_mascots::default_avatar("intern-cmo"),
            picture: picture.map(Arc::from),
            mood: Mood::Awake,
            style,
        }
    }

    #[test]
    fn the_menu_bar_mark_is_black_on_nothing() {
        let mark = mark(PX).unwrap();
        assert_eq!(at(&mark, 0.5, 0.2), [0, 0, 0, 255]);
        assert_eq!(at(&mark, 0.02, 0.02)[3], 0);
        assert!(mark.pixels().iter().all(|pixel| pixel.red() == 0));
    }

    #[test]
    fn the_tray_tile_is_a_white_mark_on_black_with_round_corners() {
        let tile = tile(PX).unwrap();
        assert_eq!(at(&tile, 0.5, 0.25), [255; 4]);
        assert_eq!(at(&tile, 0.5, 0.05), [0, 0, 0, 255]);
        assert_eq!(at(&tile, 0.0, 0.0)[3], 0);
    }

    #[test]
    fn an_intern_without_a_picture_is_its_mascot() {
        let [flat, solid] = [MascotStyle::Flat, MascotStyle::Solid]
            .map(|style| face(&intern(style, None), PX).unwrap());
        for drawn in [&flat, &solid] {
            assert_eq!(at(drawn, 0.0, 0.0)[3], 0);
            let filled = drawn.pixels().iter().filter(|p| p.alpha() == 255).count();
            assert!(filled > 100, "only {filled} pixels are filled");
        }
        assert_ne!(flat, solid);
    }

    #[test]
    fn an_interns_picture_fills_the_square_up_to_its_round_corners() {
        // Four by four orange pixels.
        let url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAIAAAAmkwkpAAAAEElEQVR42mP4XyECRwzEcQCQ4hixgFfqpAAAAABJRU5ErkJggg==";
        let drawn = face(&intern(MascotStyle::Flat, Some(url)), PX).unwrap();
        assert_eq!(at(&drawn, 0.5, 0.5), [255, 120, 20, 255]);
        assert_eq!(at(&drawn, 0.5, 0.0)[3], 255);
        assert_eq!(at(&drawn, 0.0, 0.0)[3], 0);

        // One that is no picture leaves the mascot.
        let broken = face(&intern(MascotStyle::Flat, Some("https://example.com")), PX);
        assert_eq!(broken, face(&intern(MascotStyle::Flat, None), PX));
    }
}
