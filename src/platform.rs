//! The platform: a control panel compiled into the binary, served on the
//! private listener next to the API. It is plain HTML, CSS and JS with no
//! build step, and it talks to the API with a key kept in the browser.

use axum::{
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};

use crate::AppState;

/// Scripts only from this origin. Images and inline styles are open because
/// email previews need them; the previews themselves run in sandboxed frames
/// with their own, stricter policy.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
    img-src * data: blob: cid:; font-src * data:; connect-src 'self'; frame-src 'self'; \
    object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

fn file(body: &'static str, content_type: &'static str) -> Response {
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // Small files, shipped with the binary: always revalidate so an upgrade
    // never leaves a browser on an old app.js.
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(|| async { file(include_str!("../platform/index.html"), "text/html; charset=utf-8") }))
        .route("/app.js", get(|| async { file(include_str!("../platform/app.js"), "text/javascript; charset=utf-8") }))
        .route("/style.css", get(|| async { file(include_str!("../platform/style.css"), "text/css; charset=utf-8") }))
}
