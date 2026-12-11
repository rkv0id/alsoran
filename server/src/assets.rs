//! The few files the screens need, built into the service: one stylesheet, five fonts, the mark.

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::LazyLock;

pub const CSS: &str = include_str!("../assets/app.css");
pub const WORDMARK: &str = include_str!("../assets/wordmark.svg");
const FAVICON: &str = include_str!("../assets/favicon.svg");

/// The stylesheet's address. It changes when the stylesheet does, so browsers may keep it for good.
pub static CSS_HREF: LazyLock<String> = LazyLock::new(|| {
    let hash = CSS.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("/a/app.css?v={:08x}", hash as u32)
});

pub async fn asset(Path(name): Path<String>) -> Response {
    let (kind, body): (&str, &'static [u8]) = match name.as_str() {
        "app.css" => ("text/css; charset=utf-8", CSS.as_bytes()),
        "barlow-400.woff2" => ("font/woff2", include_bytes!("../assets/barlow-400.woff2")),
        "barlow-500.woff2" => ("font/woff2", include_bytes!("../assets/barlow-500.woff2")),
        "barlow-600.woff2" => ("font/woff2", include_bytes!("../assets/barlow-600.woff2")),
        "barlow-condensed-600.woff2" => (
            "font/woff2",
            include_bytes!("../assets/barlow-condensed-600.woff2"),
        ),
        "barlow-condensed-700.woff2" => (
            "font/woff2",
            include_bytes!("../assets/barlow-condensed-700.woff2"),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
    ];
    (headers, body).into_response()
}

pub async fn favicon() -> Response {
    let headers = [
        (header::CONTENT_TYPE, "image/svg+xml"),
        (header::CACHE_CONTROL, "public, max-age=86400"),
    ];
    (headers, FAVICON).into_response()
}
