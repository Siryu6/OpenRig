//! The web app, built into the program (web/ in the source tree): plain
//! HTML, CSS and JavaScript, no build step.

/// A file of the web app: its path, content type and content
pub struct File {
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
}

const fn file(path: &'static str, content_type: &'static str, body: &'static [u8]) -> File {
    File {
        path,
        content_type,
        body,
    }
}

/// Every file of the web app. The PNG icons (phone's home screen) are made
/// from icon.svg by web/icons.sh.
pub const FILES: &[File] = &[
    file(
        "/",
        "text/html; charset=utf-8",
        include_bytes!("../../web/index.html"),
    ),
    file(
        "/app.js",
        "text/javascript; charset=utf-8",
        include_bytes!("../../web/app.js"),
    ),
    file(
        "/app.css",
        "text/css; charset=utf-8",
        include_bytes!("../../web/app.css"),
    ),
    file(
        "/icon.svg",
        "image/svg+xml",
        include_bytes!("../../web/icon.svg"),
    ),
    file(
        "/icon-192.png",
        "image/png",
        include_bytes!("../../web/icon-192.png"),
    ),
    file(
        "/icon-512.png",
        "image/png",
        include_bytes!("../../web/icon-512.png"),
    ),
    file(
        "/icon-maskable-512.png",
        "image/png",
        include_bytes!("../../web/icon-maskable-512.png"),
    ),
    file(
        "/apple-touch-icon.png",
        "image/png",
        include_bytes!("../../web/apple-touch-icon.png"),
    ),
    file(
        "/manifest.webmanifest",
        "application/manifest+json",
        include_bytes!("../../web/manifest.webmanifest"),
    ),
];
