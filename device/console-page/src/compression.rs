//! The page role's one megabyte: negotiated encodings, precomputed once per content, and a
//! strong validator.
//!
//! The page is a single embedded file, and the console answers it with `no-store`: a browser
//! re-fetches it on every load. Compressing it is therefore not an optimisation of a cached
//! response but of every response. The variants are computed on the first request for a content
//! and kept; the page normally never changes, so the cost is paid once, not per request.
//!
//! The ETag is the SHA-256 of the **uncompressed** bytes, so it is the same validator whichever
//! coding the request asks for: a 304 means "the page is what you have", and the coding is
//! renegotiated on the next full answer.
//!
//! **The validator is not a browser-cache win here.** The console's one cache layer answers
//! `no-store` on every route, so a conforming browser cache may not keep the page and never sends
//! `If-None-Match` back. The ETag is still correct and the 304 still works for a client that
//! revalidates by hand (a script, or a proxy that ignores `no-store` at its own risk); 304 reuse
//! for the page routes would need `no-cache` on those routes, not a different validator.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Mutex;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

/// A content coding this server can produce for the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Gzip,
    Brotli,
}

impl Coding {
    fn name(self) -> &'static str {
        match self {
            Coding::Gzip => "gzip",
            Coding::Brotli => "br",
        }
    }

    fn encode(self, bytes: &[u8]) -> Vec<u8> {
        match self {
            Coding::Gzip => {
                let mut encoder = flate2::write::GzEncoder::new(
                    Vec::with_capacity(bytes.len() / 3),
                    flate2::Compression::best(),
                );
                encoder
                    .write_all(bytes)
                    .expect("writing to a Vec cannot fail");
                encoder
                    .finish()
                    .expect("finishing a Vec encoder cannot fail")
            }
            Coding::Brotli => {
                let mut out = Vec::with_capacity(bytes.len() / 4);
                {
                    // Quality 6 compresses this page in tens of milliseconds once; 11 costs
                    // seconds for a few kilobytes. The result is cached, so the ratio still wins.
                    let mut encoder = brotli::CompressorWriter::new(&mut out, 4096, 6, 22);
                    encoder
                        .write_all(bytes)
                        .expect("writing to a Vec cannot fail");
                }
                out
            }
        }
    }
}

/// What one request's `Accept-Encoding` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Identity,
    Coding(Coding),
    NotAcceptable,
}

/// The quality `accept` gives `name`, or `None` when it does not mention it.
fn quality_of(accept: &str, name: &str) -> Option<f32> {
    for item in accept.split(',') {
        let mut parts = item.trim().split(';');
        let listed = parts.next().unwrap_or("").trim();
        if !listed.eq_ignore_ascii_case(name) {
            continue;
        }
        let mut quality = 1.0_f32;
        for parameter in parts {
            let parameter = parameter.trim();
            let value = parameter
                .strip_prefix("q=")
                .or_else(|| parameter.strip_prefix("Q="));
            if let Some(value) = value {
                quality = value.trim().parse().unwrap_or(0.0);
            }
        }
        return Some(quality.clamp(0.0, 1.0));
    }
    None
}

/// The quality for `name`, falling back to the `*` entry.
fn quality(accept: &str, name: &str) -> Option<f32> {
    quality_of(accept, name).or_else(|| quality_of(accept, "*"))
}

/// Whether `identity` is acceptable: an unmentioned coding is, unless `*` refuses it.
fn identity_acceptable(accept: Option<&str>) -> bool {
    match accept {
        None => true,
        Some(accept) => quality(accept, "identity").unwrap_or(1.0) > 0.0,
    }
}

/// The coding to serve for this header: the best offered one, else identity, else nothing.
fn negotiate(accept: Option<&str>) -> Choice {
    let Some(accept) = accept else {
        // No header: any coding is acceptable, and the honest default is the bytes as they are.
        return Choice::Identity;
    };
    let mut best: Option<(Coding, f32)> = None;
    // Brotli first: on an equal quality it is the better answer.
    for coding in [Coding::Brotli, Coding::Gzip] {
        let quality = quality(accept, coding.name()).unwrap_or(0.0);
        if quality > 0.0 && best.is_none_or(|(_, best)| quality > best) {
            best = Some((coding, quality));
        }
    }
    if let Some((coding, _)) = best {
        return Choice::Coding(coding);
    }
    // `identity` is acceptable unless the request refuses it, directly or through `*`.
    if identity_acceptable(Some(accept)) {
        Choice::Identity
    } else {
        Choice::NotAcceptable
    }
}

/// The SHA-256 of one body.
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// The strong validator for a digest: quoted, no `W/`.
fn etag(digest: &[u8; 32]) -> String {
    let mut tag = String::with_capacity(67);
    tag.push('"');
    for byte in digest {
        write!(tag, "{byte:02x}").expect("writing to a String cannot fail");
    }
    tag.push('"');
    tag
}

/// One cached encoding of one content.
struct Variant {
    digest: [u8; 32],
    coding: Coding,
    /// `Bytes`, not `Vec`: every answer clones the cached body and the clone must not copy it.
    bytes: Bytes,
}

/// How many encoded bodies are kept: the page and the icon in both codings, with room to spare.
///
/// The cache can hold more than one body on purpose. A single slot per coding would make an icon
/// request evict the page's megabyte variant, and the next page load would recompress it.
const CACHE_ENTRIES: usize = 8;

/// The compressed variants of the static bodies, keyed by content and coding.
///
/// A page served from a directory can change between requests: the digest is the key, so a
/// changed page is a miss and never answers with the previous page's bytes. Old entries age out
/// at the tail; the newest entries are the ones this process is serving.
#[derive(Default)]
pub(crate) struct Variants {
    entries: Mutex<Vec<Variant>>,
}

impl Variants {
    fn encoded(&self, coding: Coding, digest: &[u8; 32], source: &[u8]) -> Bytes {
        // A panic in one request must not stop the page from being served; the values are
        // replaced rather than repaired, so the lock is taken back from its poison.
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(found) = entries
            .iter()
            .find(|variant| variant.coding == coding && &variant.digest == digest)
        {
            return found.bytes.clone();
        }
        let bytes = Bytes::from(coding.encode(source));
        entries.insert(
            0,
            Variant {
                digest: *digest,
                coding,
                bytes: bytes.clone(),
            },
        );
        entries.truncate(CACHE_ENTRIES);
        bytes
    }
}

/// Every `Accept-Encoding` value, joined: a header may legally be sent more than once.
fn accept_encoding(headers: &HeaderMap) -> Option<String> {
    joined_header(headers, header::ACCEPT_ENCODING)
}

/// Every `If-None-Match` value, joined.
fn if_none_match(headers: &HeaderMap) -> Option<String> {
    joined_header(headers, header::IF_NONE_MATCH)
}

fn joined_header(headers: &HeaderMap, name: header::HeaderName) -> Option<String> {
    let mut joined = String::new();
    for value in headers.get_all(name) {
        let Ok(value) = value.to_str() else {
            continue;
        };
        if !joined.is_empty() {
            joined.push(',');
        }
        joined.push_str(value);
    }
    (!joined.is_empty()).then_some(joined)
}

/// Whether `If-None-Match` names this validator. The comparison is the weak one RFC 9110
/// requires for this header: `W/"x"` matches `"x"`.
fn matches(if_none_match: &str, etag: &str) -> bool {
    if_none_match.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate).eq(etag)
    })
}

/// One static body, answered with the coding the request accepts and a strong validator.
///
/// `content_type` is the media type of the bytes as they are; an encoded answer keeps it, because
/// `Content-Encoding` describes the transfer, not the type. A coding that does not make the body
/// smaller is never used.
pub(crate) fn respond(
    variants: &Variants,
    content_type: &'static str,
    source: &[u8],
    headers: &HeaderMap,
) -> Response {
    let digest = digest(source);
    let etag = etag(&digest);

    if let Some(requested) = if_none_match(headers) {
        if matches(&requested, &etag) {
            let mut response = StatusCode::NOT_MODIFIED.into_response();
            response.headers_mut().insert(
                header::ETAG,
                HeaderValue::from_str(&etag).expect("hex is a header value"),
            );
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            return response;
        }
    }

    let accept = accept_encoding(headers);
    let choice = negotiate(accept.as_deref());
    let (coding, bytes) = match choice {
        Choice::NotAcceptable => {
            let mut response =
                (StatusCode::NOT_ACCEPTABLE, "no acceptable content coding").into_response();
            response
                .headers_mut()
                .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            return response;
        }
        Choice::Identity => (None, Bytes::copy_from_slice(source)),
        Choice::Coding(coding) => {
            let encoded = variants.encoded(coding, &digest, source);
            // The size rule is a preference, not a licence to send what the request refused: when
            // identity is unacceptable the acceptable coding is the answer even if it is larger.
            if encoded.len() < source.len() || !identity_acceptable(accept.as_deref()) {
                (Some(coding), encoded)
            } else {
                (None, Bytes::copy_from_slice(source))
            }
        }
    };

    let mut response = Response::new(Body::from(bytes));
    let response_headers = response.headers_mut();
    response_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    if let Some(coding) = coding {
        response_headers.insert(
            header::CONTENT_ENCODING,
            HeaderValue::from_static(coding.name()),
        );
    }
    response_headers.insert(
        header::ETAG,
        HeaderValue::from_str(&etag).expect("hex is a header value"),
    );
    response_headers.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_accept(accept: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_str(accept).expect("a header value"),
        );
        headers
    }

    fn coding_of(response: &Response) -> Option<&str> {
        response
            .headers()
            .get(header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
    }

    fn vary_of(response: &Response) -> Option<&str> {
        response
            .headers()
            .get(header::VARY)
            .and_then(|value| value.to_str().ok())
    }

    /// A body no coding makes smaller: gzip's own header is longer than this.
    const TINY: &[u8] = b"x";

    #[test]
    fn an_uncompressible_body_is_identity_when_identity_is_accepted() {
        let variants = Variants::default();
        let response = respond(&variants, "text/plain", TINY, &with_accept("gzip"));
        assert_eq!(coding_of(&response), None, "the size rule prefers identity");
    }

    /// `identity;q=0` is a refusal, not a preference: the acceptable coding is sent even when the
    /// size rule would have preferred identity.
    #[test]
    fn a_refused_identity_is_answered_with_the_acceptable_coding() {
        let variants = Variants::default();
        let response = respond(
            &variants,
            "text/plain",
            TINY,
            &with_accept("gzip, identity;q=0"),
        );
        assert_eq!(coding_of(&response), Some("gzip"));
        assert_eq!(vary_of(&response), Some("Accept-Encoding"));
    }

    /// `*;q=0` refuses every coding it does not name, identity included.
    #[test]
    fn a_star_refusal_refuses_identity_too() {
        let variants = Variants::default();
        let response = respond(&variants, "text/plain", TINY, &with_accept("*;q=0"));
        assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
        assert_eq!(vary_of(&response), Some("Accept-Encoding"));
    }

    #[test]
    fn a_refused_identity_with_no_acceptable_coding_is_406_with_vary() {
        let variants = Variants::default();
        let response = respond(&variants, "text/plain", TINY, &with_accept("identity;q=0"));
        assert_eq!(response.status(), StatusCode::NOT_ACCEPTABLE);
        assert_eq!(vary_of(&response), Some("Accept-Encoding"));
    }

    /// The validator answers a conditional request: the 304 is the one reuse the ETag buys, and
    /// it carries Vary because the coding was renegotiated.
    #[test]
    fn a_matching_validator_answers_304_with_vary() {
        let variants = Variants::default();
        let digest = digest(TINY);
        let tag = etag(&digest);
        let mut headers = with_accept("gzip");
        headers.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&tag).expect("a header value"),
        );
        let response = respond(&variants, "text/plain", TINY, &headers);
        assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(vary_of(&response), Some("Accept-Encoding"));
    }
}
