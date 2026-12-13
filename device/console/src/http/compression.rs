//! What the compression layer may encode: a JSON answer, and nothing else.
//!
//! Split from `http.rs` as one contiguous section: the `OnlyJson` predicate, the smallest
//! body worth encoding, and `compressible()`. `compressible` is `pub(super)` because the
//! router in `http/console.rs` mounts the compression layer with it; the predicate and the
//! size bound stay private to this module.

use axum::http::header;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};

/// Compress only a JSON answer.
#[derive(Clone, Copy, Debug, Default)]
struct OnlyJson;

impl Predicate for OnlyJson {
    fn should_compress<B>(&self, response: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false)
    }
}

/// The smallest body worth encoding: below this a coding's own header costs more than it saves.
const COMPRESS_MIN_BYTES: u16 = 256;

/// What the compression layer may encode: a JSON answer, and nothing else.
///
/// The console carries bodies that must cross untouched: the terminal stream and the page's event
/// feed are server-sent events (a reader consumes them as they are written, so a coding on top
/// would have to buffer to buy anything), the page and the brand mark are already compressed by
/// their own crate, the installer download is a two-hundred-megabyte executable, and a screenshot
/// is PNG. The allow-list is the content type, not a list of paths: every JSON answer - the MCP
/// door included, which answers JSON by contract and refuses a stream-only client - is covered,
/// and a route added later is covered without touching this.
pub(super) fn compressible() -> impl Predicate {
    SizeAbove::new(COMPRESS_MIN_BYTES)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE)
        .and(OnlyJson)
}
