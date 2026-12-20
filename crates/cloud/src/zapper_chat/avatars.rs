//! Rendered Zapper mascot avatars served to external chat bridges (Slack, Discord).
use crate::error::ApiError;
use axum::{
    extract::Path,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use zuse_protocol::{
    chat_bridges::{avatar_id_ok, picture_path_ok},
    zappers::{Zapper, ZapperAvatar, avatar_image_ok},
};

/// Side of the rendered avatar; Slack and Discord scale icons down from here.
pub(crate) const AVATAR_SIZE: u32 = 512;

fn unavailable() -> ApiError {
    ApiError::unavailable("zapper_avatar_unavailable")
}

/// The mascot on a pale tint of its colour, edge to edge: chat apps apply
/// their own rounded mask.
pub(crate) fn render_avatar(avatar: &ZapperAvatar) -> Result<Vec<u8>, ApiError> {
    use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};
    use zuse_protocol::presentation::zapper_mascots::{Act, SIDE, Step, draw, resolve, still_pose};
    let (mascot, color) = resolve(avatar);
    let mut image = Pixmap::new(AVATAR_SIZE, AVATAR_SIZE).ok_or_else(unavailable)?;
    let channel = |shift: u32| ((color.body >> shift) & 255) as f32 / 255.;
    let pale = |shift| 0.8 + 0.2 * channel(shift);
    image.fill(Color::from_rgba(pale(16), pale(8), pale(0), 1.).ok_or_else(unavailable)?);
    let middle = AVATAR_SIZE as f32 / 2.;
    let scale = AVATAR_SIZE as f32 / SIDE as f32 * 0.8;
    for layer in draw(&still_pose(mascot, Act::Idle), color.body) {
        let mut path = PathBuilder::new();
        for step in layer.steps() {
            let at = |p: (f64, f64)| (p.0 as f32, p.1 as f32);
            match step {
                Step::Move(p) => path.move_to(at(p).0, at(p).1),
                Step::Line(p) => path.line_to(at(p).0, at(p).1),
                Step::Curve(a, b, p) => {
                    let (a, b, p) = (at(a), at(b), at(p));
                    path.cubic_to(a.0, a.1, b.0, b.1, p.0, p.1);
                }
            }
        }
        path.close();
        let path = path.finish().ok_or_else(unavailable)?;
        let mut paint = Paint::default();
        let [_, r, g, b] = layer.color.to_be_bytes();
        paint.set_color_rgba8(r, g, b, (layer.alpha * 255.).round() as u8);
        image.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::from_row(scale, 0., 0., scale, middle, middle),
            None,
        );
    }
    image.encode_png().map_err(|_| unavailable())
}

pub(crate) async fn avatar(Path((mascot, file)): Path<(String, String)>) -> Response {
    let color = file.strip_suffix(".png").unwrap_or("");
    if !avatar_id_ok(&mascot) || !avatar_id_ok(color) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match render_avatar(&ZapperAvatar {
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

/// Where a bridge's `/pictures/` route serves `zapper`'s own picture, or
/// `None` when it has none (the mascot stands in).
pub(crate) fn picture_path(workspace: &str, zapper: &Zapper) -> Option<String> {
    let image = zapper
        .config
        .avatar_image
        .as_deref()
        .filter(|image| avatar_image_ok(image))?;
    Some(format!("{workspace}/{}/{}", zapper.id, picture_file(image)))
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
/// Serve the picture at `workspace/zapper/file` while it is still the
/// Zapper's current one. Chat apps fetch it without credentials.
pub(crate) async fn picture(
    app: &crate::routes::AppState,
    workspace: &str,
    zapper: &str,
    file: &str,
) -> Response {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    if !picture_path_ok(&format!("{workspace}/{zapper}/{file}")) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Some(runtime) = app.runtime.as_ref() else {
        return unavailable().into_response();
    };
    let image = match runtime.zapper_picture(workspace, zapper).await {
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
    fn a_mascot_renders_on_a_pale_tint_of_its_colour() {
        let avatar = ZapperAvatar {
            mascot: "bolt".into(),
            color: "blue".into(),
        };
        let image = tiny_skia::Pixmap::decode_png(&render_avatar(&avatar).unwrap()).unwrap();
        assert_eq!((image.width(), image.height()), (AVATAR_SIZE, AVATAR_SIZE));
        let at = |x, y| {
            let c = image.pixel(x, y).unwrap().demultiply();
            [c.red(), c.green(), c.blue()]
        };
        assert_eq!(at(2, 2), [207, 232, 254]);
        assert_eq!(at(AVATAR_SIZE / 2, 90), [0x10, 0x8d, 0xfb]);
    }

    #[test]
    fn a_new_picture_gets_a_new_address_the_route_accepts() {
        let png = picture_file("data:image/png;base64,iVBORw0KGgo=");
        let other = picture_file("data:image/png;base64,iVBORw0KGgoA");
        let jpeg = picture_file("data:image/jpeg;base64,/9j/4AAQ");
        assert!(png.ends_with(".png") && jpeg.ends_with(".jpg"));
        assert_ne!(png, other);
        for file in [png, other, jpeg] {
            assert!(
                picture_path_ok(&format!("workspace_1/zapper-1/{file}")),
                "{file}"
            );
        }
    }
}
