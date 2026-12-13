//! The web app, built into the program (web/ in the source tree): plain
//! HTML, CSS and JavaScript, no build step.

use axum::http::header;
use axum::response::IntoResponse;

const INDEX: &str = include_str!("../../web/index.html");
const SCRIPT: &str = include_str!("../../web/app.js");
const STYLE: &str = include_str!("../../web/app.css");
const ICON: &str = include_str!("../../web/icon.svg");
const MANIFEST: &str = include_str!("../../web/manifest.webmanifest");

pub async fn index() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], INDEX)
}

pub async fn script() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
        SCRIPT,
    )
}

pub async fn style() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], STYLE)
}

pub async fn icon() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/svg+xml")], ICON)
}

pub async fn manifest() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/manifest+json")],
        MANIFEST,
    )
}

/// PNG icons for the phone's home screen, made from icon.svg by
/// web/icons.sh
const ICON_192: &[u8] = include_bytes!("../../web/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../../web/icon-512.png");
const ICON_MASKABLE: &[u8] = include_bytes!("../../web/icon-maskable-512.png");
const APPLE_TOUCH_ICON: &[u8] = include_bytes!("../../web/apple-touch-icon.png");

fn png(bytes: &'static [u8]) -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png")], bytes)
}

pub async fn icon_192() -> impl IntoResponse {
    png(ICON_192)
}

pub async fn icon_512() -> impl IntoResponse {
    png(ICON_512)
}

pub async fn icon_maskable() -> impl IntoResponse {
    png(ICON_MASKABLE)
}

pub async fn apple_touch_icon() -> impl IntoResponse {
    png(APPLE_TOUCH_ICON)
}
