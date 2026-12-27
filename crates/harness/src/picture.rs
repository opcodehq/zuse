//! Pictures as a conversation keeps them. A picture stays in the history and is
//! sent again with every message, so it is made small once, when it arrives.
use image::{DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder};
use std::io::Cursor;

/// Longest side kept. Models see no more detail in a larger picture.
const SIDE: u32 = 2048;
/// A picture up to this size and [`SIDE`] is kept as it came.
const ROOM: usize = 1024 * 1024;

/// `bytes` with their media type, small enough to send again and again. What
/// can't be read as a picture is returned as it came.
pub fn fit(media_type: &str, bytes: Vec<u8>) -> (String, Vec<u8>) {
    match smaller(media_type, &bytes) {
        Some((media_type, bytes)) => (media_type.into(), bytes),
        None => (media_type.into(), bytes),
    }
}

fn smaller(media_type: &str, bytes: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let (width, height) = decoder.dimensions();
    if width.max(height) <= SIDE && bytes.len() <= ROOM {
        return None;
    }
    // A phone stores a photo sideways and says so beside it. Saving it again
    // drops that remark.
    let turned = decoder.orientation().ok()?;
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(turned);
    if width.max(height) > SIDE {
        picture = picture.thumbnail(SIDE, SIDE);
    }
    // Text and lines stay sharp as PNG, when that is small enough.
    if media_type != "image/jpeg" {
        let mut png = Vec::new();
        DynamicImage::ImageRgba8(picture.to_rgba8())
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        if png.len() <= ROOM {
            return Some(("image/png", png));
        }
    }
    let mut flat = picture.to_rgba8();
    for pixel in flat.pixels_mut() {
        let [red, green, blue, seen] = pixel.0;
        let on_white = |color: u8| {
            ((u32::from(color) * u32::from(seen) + 255 * (255 - u32::from(seen))) / 255) as u8
        };
        pixel.0 = [on_white(red), on_white(green), on_white(blue), 255];
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 85)
        .encode_image(&DynamicImage::ImageRgba8(flat).to_rgb8())
        .ok()?;
    Some(("image/jpeg", jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, Rgb, RgbImage, Rgba, RgbaImage};

    fn encoded(picture: impl Into<DynamicImage>, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        picture
            .into()
            .write_to(&mut Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }
    /// Noise: the most bytes a picture of this size can take.
    fn noise(width: u32, height: u32) -> RgbImage {
        let mut seed = 7u32;
        RgbImage::from_fn(width, height, |_, _| {
            Rgb([0; 3].map(|_: u8| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            }))
        })
    }

    #[test]
    fn a_small_picture_is_kept_as_it_came() {
        let bytes = encoded(noise(64, 64), image::ImageFormat::Png);
        assert_eq!(fit("image/png", bytes.clone()), ("image/png".into(), bytes));
    }

    #[test]
    fn what_is_no_picture_is_kept_as_it_came() {
        let bytes = b"\x89PNG\r\n\x1a\nnot really".to_vec();
        assert_eq!(fit("image/png", bytes.clone()), ("image/png".into(), bytes));
    }

    #[test]
    fn a_large_screenshot_keeps_its_shape_and_stays_sharp() {
        let screenshot = RgbImage::from_fn(5120, 2880, |x, _| Rgb([(x / 640 * 30) as u8; 3]));
        let (kind, bytes) = fit("image/png", encoded(screenshot, image::ImageFormat::Png));
        assert_eq!(kind, "image/png");
        let kept = image::load_from_memory(&bytes).unwrap();
        assert_eq!(kept.dimensions(), (2048, 1152));
    }

    #[test]
    fn a_large_photo_becomes_small_enough_to_send_again() {
        let photo = encoded(noise(3000, 2000), image::ImageFormat::Png);
        let before = photo.len();
        let (kind, bytes) = fit("image/png", photo);
        assert_eq!(kind, "image/jpeg");
        assert!(bytes.len() < before / 4, "{before} became {}", bytes.len());
    }

    #[test]
    fn what_is_see_through_becomes_white_not_black() {
        let mut picture: RgbaImage = DynamicImage::ImageRgb8(noise(2400, 1600)).to_rgba8();
        for (x, y) in (0..200u32).flat_map(|x| (0..200u32).map(move |y| (x, y))) {
            picture.put_pixel(x, y, Rgba([0, 0, 0, 0]));
        }
        let (kind, bytes) = fit("image/png", encoded(picture, image::ImageFormat::Png));
        assert_eq!(kind, "image/jpeg");
        let corner = image::load_from_memory(&bytes).unwrap().get_pixel(40, 40);
        assert!(corner.0[..3].iter().all(|color| *color > 240), "{corner:?}");
    }

    /// A phone photo taken upright: stored on its side, with a remark.
    #[test]
    fn a_photo_taken_upright_stays_upright() {
        let mut picture = RgbImage::from_pixel(3000, 2000, Rgb([0, 0, 200]));
        for (x, y) in (0..1500u32).flat_map(|x| (0..2000u32).map(move |y| (x, y))) {
            picture.put_pixel(x, y, Rgb([200, 0, 0]));
        }
        let plain = encoded(picture, image::ImageFormat::Jpeg);
        // "Turn it a quarter to the right": orientation 6.
        let exif = b"\xff\xe1\x00\x22Exif\x00\x00MM\x00\x2a\x00\x00\x00\x08\x00\x01\x01\x12\x00\x03\x00\x00\x00\x01\x00\x06\x00\x00\x00\x00\x00\x00";
        let photo = [&plain[..2], exif, &plain[2..]].concat();
        let (_, bytes) = fit("image/jpeg", photo);
        let kept = image::load_from_memory(&bytes).unwrap();
        let (width, height) = kept.dimensions();
        assert!(width < height, "{width}x{height}");
        // What was on the left is now on top.
        assert!(kept.get_pixel(width / 2, 50).0[0] > 150);
        assert!(kept.get_pixel(width / 2, height - 50).0[2] > 150);
    }
}
