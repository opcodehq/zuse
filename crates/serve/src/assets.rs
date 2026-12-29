//! Browser delivery shared by the engine and relay. Keep compression and
//! caching off authenticated APIs and long-lived WebSocket transports.
use axum::{
    Router,
    extract::Request,
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use std::path::PathBuf;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
};

pub(crate) fn router(directory: PathBuf) -> Router {
    Router::new()
        .fallback_service(
            ServeDir::new(&directory)
                .precompressed_br()
                .precompressed_gzip()
                .not_found_service(ServeFile::new(directory.join("index.html"))),
        )
        // Streaming gzip also covers builds without precompressed sidecars.
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(cache_policy))
        .layer(middleware::from_fn(view_headers))
}

/// The page around an MCP server's view has headers of its own, which name what
/// the view may reach.
async fn view_headers(request: Request, next: Next) -> Response {
    let headers = request
        .uri()
        .path()
        .ends_with("/mcp-view.html")
        .then(|| zuse_mcp_apps::shell_headers(request.uri().query().unwrap_or_default()));
    let mut response = next.run(request).await;
    for (name, value) in headers.into_iter().flatten() {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response
                .headers_mut()
                .insert(HeaderName::from_static(name), value);
        }
    }
    response
}

async fn cache_policy(request: Request, next: Next) -> Response {
    let fingerprinted = fingerprinted_asset(request.uri().path());
    let mut response = next.run(request).await;
    let html = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"));
    // SPA fallbacks and entry HTML must always discover the current build.
    // Only content-addressed files can safely survive a deployment in cache.
    let policy = if (response.status().is_success()
        || response.status() == StatusCode::NOT_MODIFIED)
        && fingerprinted
        && !html
    {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(policy));
    // Precompressed ServeDir responses also vary by the negotiated encoding.
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("accept-encoding"));
    response
}

fn fingerprinted_asset(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if !matches!(extension, "wasm" | "js" | "css" | "woff" | "woff2") {
        return false;
    }
    // Trunk names Rust output zuse-web-<hex>_bg.wasm and zuse-web-<hex>.js.
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    let hash = |value: &str| value.len() >= 8 && value.bytes().all(|byte| byte.is_ascii_hexdigit());
    stem.rsplit_once('-').is_some_and(|(_, value)| hash(value))
        || stem.split_once('-').is_some_and(|(value, _)| hash(value))
}
