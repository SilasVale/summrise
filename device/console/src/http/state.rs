//! The console state: the `Console` handle, `Inner`, its accessors and the compression policy.
//!
//! Split from the parent `http.rs`; the parent re-exports `Console`, `Inner` and
//! `AppState`, so every existing path is unchanged. The parent's own items and imports
//! come in through the glob, so the moved block stays verbatim.

use super::*;
use axum::http::header;

/// The loaded console. Cloning it is cloning the `Arc`; the router shares this state.
#[derive(Clone)]
pub struct Console {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    /// The registered devices the `/health` count reads.
    pub(crate) devices: Mutex<DeviceRegistry>,
    pub(crate) audit: Audit,
    pub(crate) denials: Denials,
    pub(crate) now: Now,
    pub(crate) started: Instant,
    /// What `/health` reports as this build.
    pub(crate) version: String,
    /// The data directory: the staged installer directory (`<data>/installer`) and the console's
    /// legacy stores live here.
    pub(crate) data: std::path::PathBuf,
}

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
/// The console carries bodies that must cross untouched: the installer download is a
/// two-hundred-megabyte executable. The page and its brand mark are served by the device entry,
/// not here. The allow-list is the content type, not a list of paths: every JSON answer the
/// remaining routes write - `/health` included - is covered, and a route added later is covered
/// without touching this.
pub(crate) fn compressible() -> impl Predicate {
    SizeAbove::new(COMPRESS_MIN_BYTES)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE)
        .and(OnlyJson)
}

/// The state axum hands to every handler and extractor.
pub(crate) type AppState = Arc<Inner>;
