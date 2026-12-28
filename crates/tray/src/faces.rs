//! The Interns' faces for the menu, as the rest of the app shows them.

use resvg::tiny_skia::Pixmap;
use zuse_protocol::interns::avatar_image_ok;
use zuse_protocol::presentation::intern_mascots::{self, Act, Layer, MascotStyle, SIDE};

use crate::icons;
use crate::menu::Face;

/// The user's picture for an Intern with round corners, or its mascot.
pub(crate) fn draw(face: &Face, px: u32) -> Option<Pixmap> {
    if let Some(url) = face.picture.as_deref().filter(|url| avatar_image_ok(url)) {
        let picture = format!(
            r#"<clipPath id="corners"><rect width="100" height="100" rx="22"/></clipPath>
            <image width="100" height="100" preserveAspectRatio="xMidYMid slice"
                clip-path="url(#corners)" href="{url}"/>"#
        );
        return icons::draw("0 0 100 100", &picture, px);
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
    icons::draw(&format!("{0} {0} {SIDE} {SIDE}", -SIDE / 2.), &paths, px)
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
    fn an_intern_without_a_picture_is_its_mascot() {
        let [flat, solid] = [MascotStyle::Flat, MascotStyle::Solid]
            .map(|style| draw(&intern(style, None), PX).unwrap());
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
        let drawn = draw(&intern(MascotStyle::Flat, Some(url)), PX).unwrap();
        assert_eq!(at(&drawn, 0.5, 0.5), [255, 120, 20, 255]);
        assert_eq!(at(&drawn, 0.5, 0.0)[3], 255);
        assert_eq!(at(&drawn, 0.0, 0.0)[3], 0);

        // One that is no picture leaves the mascot.
        let broken = draw(&intern(MascotStyle::Flat, Some("https://example.com")), PX);
        assert_eq!(broken, draw(&intern(MascotStyle::Flat, None), PX));
    }
}
