//! Rendered Intern mascot avatars served to external chat bridges (Slack, Discord).
use crate::error::ApiError;
use axum::{
    extract::Path,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use zuse_protocol::{
    chat_bridges::{avatar_id_ok, picture_path_ok},
    interns::{Intern, InternAvatar, avatar_image_ok},
};

/// Side of the rendered avatar; Slack and Discord scale icons down from here.
pub(crate) const AVATAR_SIZE: u32 = 512;

fn unavailable() -> ApiError {
    ApiError::unavailable("intern_avatar_unavailable")
}

/// Render edge to edge: chat apps apply their own rounded mask.
pub(crate) fn render_avatar(avatar: &InternAvatar) -> Result<Vec<u8>, ApiError> {
    use zuse_protocol::presentation::intern_mascots::{self, Face};
    let (mascot, color) = intern_mascots::resolve(avatar);
    let size = AVATAR_SIZE as usize;
    let mut pixels = vec![0; size * size * 3];
    for py in 0..size {
        for px in 0..size {
            let x = (px as f32 + 0.5) / size as f32;
            let y = (py as f32 + 0.5) / size as f32;
            let disc = |cx: f32, cy: f32, r: f32| (x - cx).hypot(y - cy) <= r;
            let pill = |left: f32, top: f32, w: f32, h: f32, r: f32| {
                let dx = ((x - (left + w / 2.)).abs() - (w / 2. - r)).max(0.);
                let dy = ((y - (top + h / 2.)).abs() - (h / 2. - r)).max(0.);
                dx.hypot(dy) <= r
            };
            let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32, width: f32| {
                let dx = x - cx;
                let dy = y - cy;
                let angle = dy.atan2(dx).to_degrees().rem_euclid(360.);
                (dx.hypot(dy) - r).abs() <= width / 2. && angle >= from && angle <= to
            };
            let ink = match mascot.face {
                Face::Smile => {
                    disc(0.37, 0.44, 0.072)
                        || disc(0.63, 0.44, 0.072)
                        || arc(0.5, 0.53, 0.14, 25., 155., 0.065)
                }
                Face::Tall => {
                    pill(0.325, 0.36, 0.11, 0.22, 0.055) || pill(0.565, 0.36, 0.11, 0.22, 0.055)
                }
                Face::Visor => {
                    pill(0.2, 0.37, 0.6, 0.19, 0.095)
                        && !disc(0.37, 0.465, 0.042)
                        && !disc(0.63, 0.465, 0.042)
                }
                Face::Cyclops => disc(0.5, 0.46, 0.19) && !disc(0.555, 0.405, 0.06),
                Face::Happy => {
                    arc(0.36, 0.49, 0.085, 200., 340., 0.07)
                        || arc(0.64, 0.49, 0.085, 200., 340., 0.07)
                        || arc(0.5, 0.57, 0.08, 25., 155., 0.06)
                }
                Face::Shades => {
                    pill(0.235, 0.38, 0.235, 0.15, 0.05)
                        || pill(0.53, 0.38, 0.235, 0.15, 0.05)
                        || pill(0.44, 0.405, 0.12, 0.04, 0.02)
                        || pill(0.42, 0.65, 0.16, 0.045, 0.0225)
                }
                Face::Wink => {
                    disc(0.37, 0.44, 0.072)
                        || pill(0.55, 0.425, 0.16, 0.05, 0.025)
                        || arc(0.53, 0.53, 0.12, 30., 120., 0.065)
                }
                Face::Sleepy => {
                    arc(0.36, 0.42, 0.085, 20., 160., 0.065)
                        || arc(0.64, 0.42, 0.085, 20., 160., 0.065)
                        || disc(0.5, 0.65, 0.05)
                }
                Face::Blush => {
                    disc(0.37, 0.45, 0.068) || disc(0.63, 0.45, 0.068) || disc(0.5, 0.6, 0.042)
                }
            };
            let rgb = if ink { 0x161616 } else { color.body };
            let mut rgb = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8];
            if !ink
                && mascot.face == Face::Blush
                && (disc(0.27, 0.58, 0.075) || disc(0.73, 0.58, 0.075))
            {
                let (cheek, alpha) = if color.body == 0xff8fbf {
                    (color.shade, 1.)
                } else {
                    (0xff6b8b, 0.55)
                };
                for (channel, shift) in rgb.iter_mut().zip([16, 8, 0]) {
                    *channel = (*channel as f32 * (1. - alpha)
                        + ((cheek >> shift) & 255) as f32 * alpha)
                        .round() as u8;
                }
            }
            let at = (py * size + px) * 3;
            pixels[at..at + 3].copy_from_slice(&rgb);
        }
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, AVATAR_SIZE, AVATAR_SIZE);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|_| unavailable())?;
    writer
        .write_image_data(&pixels)
        .map_err(|_| unavailable())?;
    writer.finish().map_err(|_| unavailable())?;
    Ok(out)
}

pub(crate) async fn avatar(Path((mascot, file)): Path<(String, String)>) -> Response {
    let color = file.strip_suffix(".png").unwrap_or("");
    if !avatar_id_ok(&mascot) || !avatar_id_ok(color) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match render_avatar(&InternAvatar {
        mascot,
        color: color.to_owned(),
    }) {
        Ok(bytes) => (
            [
                (header::CONTENT_TYPE, HeaderValue::from_static("image/png")),
                (
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("public, max-age=86400"),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(error) => error.into_response(),
    }
}

/// Where a bridge's `/pictures/` route serves `intern`'s own picture, or
/// `None` when it has none (the mascot stands in).
pub(crate) fn picture_path(workspace: &str, intern: &Intern) -> Option<String> {
    let image = intern
        .config
        .avatar_image
        .as_deref()
        .filter(|image| avatar_image_ok(image))?;
    Some(format!("{workspace}/{}/{}", intern.id, picture_file(image)))
        .filter(|p| picture_path_ok(p))
}
fn picture_file(image: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = format!("{:x}", Sha256::digest(image.as_bytes()));
    let extension = if image.starts_with("data:image/jpeg;") {
        "jpg"
    } else {
        "png"
    };
    format!("{}.{extension}", &hash[..16])
}
/// Serve the picture at `workspace/intern/file` while it is still the
/// Intern's current one. Chat apps fetch it without credentials.
pub(crate) async fn picture(
    app: &crate::routes::AppState,
    workspace: &str,
    intern: &str,
    file: &str,
) -> Response {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    if !picture_path_ok(&format!("{workspace}/{intern}/{file}")) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(runtime) = app.runtime.as_ref() else {
        return unavailable().into_response();
    };
    let image = match runtime.intern_picture(workspace, intern).await {
        Ok(Some(image)) if picture_file(&image) == file => image,
        Ok(_) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return error.into_response(),
    };
    let Some((kind, data)) = image
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (Ok(kind), Ok(bytes)) = (HeaderValue::from_str(kind), STANDARD.decode(data)) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (header::CONTENT_TYPE, kind),
            // The address names these bytes, so they never change under it.
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
        ],
        bytes,
    )
        .into_response()
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn a_new_picture_gets_a_new_address_the_route_accepts() {
        let png = picture_file("data:image/png;base64,iVBORw0KGgo=");
        let other = picture_file("data:image/png;base64,iVBORw0KGgoA");
        let jpeg = picture_file("data:image/jpeg;base64,/9j/4AAQ");
        assert!(png.ends_with(".png") && jpeg.ends_with(".jpg"));
        assert_ne!(png, other);
        for file in [png, other, jpeg] {
            assert!(
                picture_path_ok(&format!("workspace_1/intern-1/{file}")),
                "{file}"
            );
        }
    }
}
