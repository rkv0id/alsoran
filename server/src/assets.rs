//! The few files the screens need, built into the service: one stylesheet, five fonts, the mark.

use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use std::sync::LazyLock;

pub const CSS: &str = include_str!("../assets/app.css");
pub const WORDMARK: &str = include_str!("../assets/wordmark.svg");
const FAVICON: &str = include_str!("../assets/favicon.svg");
const HOVER: &str = include_str!("../assets/hover.js");
const KIT: &str = include_str!("../assets/kit.css");
const COPY: &str = include_str!("../assets/copy.js");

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
        "hover.js" => ("text/javascript; charset=utf-8", HOVER.as_bytes()),
        "copy.js" => ("text/javascript; charset=utf-8", COPY.as_bytes()),
        "icon-180.png" => ("image/png", include_bytes!("../assets/icon-180.png")),
        "icon-192.png" => ("image/png", include_bytes!("../assets/icon-192.png")),
        "icon-512.png" => ("image/png", include_bytes!("../assets/icon-512.png")),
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
        "inter-400.woff2" => ("font/woff2", include_bytes!("../assets/inter-400.woff2")),
        "inter-500.woff2" => ("font/woff2", include_bytes!("../assets/inter-500.woff2")),
        "inter-700.woff2" => ("font/woff2", include_bytes!("../assets/inter-700.woff2")),
        "roboto-400.woff2" => ("font/woff2", include_bytes!("../assets/roboto-400.woff2")),
        "roboto-500.woff2" => ("font/woff2", include_bytes!("../assets/roboto-500.woff2")),
        "roboto-700.woff2" => ("font/woff2", include_bytes!("../assets/roboto-700.woff2")),
        "ibm-plex-sans-400.woff2" => (
            "font/woff2",
            include_bytes!("../assets/ibm-plex-sans-400.woff2"),
        ),
        "ibm-plex-sans-500.woff2" => (
            "font/woff2",
            include_bytes!("../assets/ibm-plex-sans-500.woff2"),
        ),
        "ibm-plex-sans-700.woff2" => (
            "font/woff2",
            include_bytes!("../assets/ibm-plex-sans-700.woff2"),
        ),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
    ];
    (headers, body).into_response()
}

/// What a phone or a laptop needs to install alsoran as an app: a name, where it starts, how it
/// opens, and its icon. It still needs the tailnet; nothing is kept on the device.
pub async fn manifest() -> Response {
    let body = r##"{"name":"alsoran","short_name":"alsoran","description":"A very light experiment tracker.","start_url":"/","scope":"/","display":"standalone","background_color":"#0f3a63","theme_color":"#12436f","icons":[{"src":"/a/icon-192.png","sizes":"192x192","type":"image/png","purpose":"any maskable"},{"src":"/a/icon-512.png","sizes":"512x512","type":"image/png","purpose":"any maskable"}]}"##;
    let headers = [
        (header::CONTENT_TYPE, "application/manifest+json"),
        (header::CACHE_CONTROL, "public, max-age=86400"),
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

/// The hover script's address, changing with its content like the stylesheet's.
pub static HOVER_HREF: LazyLock<String> = LazyLock::new(|| {
    let hash = HOVER.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("/a/hover.js?v={:08x}", hash as u32)
});

/// The copy script's address, changing with its content like the stylesheet's.
pub static COPY_HREF: LazyLock<String> = LazyLock::new(|| {
    let hash = COPY.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("/a/copy.js?v={:08x}", hash as u32)
});

/// The style kit for figures: the look's colours, type and sizes in one small file.
pub async fn kit() -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/css; charset=utf-8"),
        (header::CACHE_CONTROL, "public, max-age=3600"),
    ];
    (headers, KIT).into_response()
}
