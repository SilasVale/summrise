//! The HTTP/1.1 exchange with one broker: send one request, read one response.
//!
//! The broker speaks a tiny HTTP surface over TCP or TLS. This module owns the
//! socket, the pinned TLS client, the request writer and the bounded response
//! reader; [`super::Rendezvous`] decides what to ask and what an answer means.

use std::sync::Arc;
use std::time::Duration;

use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::endpoint;
use crate::frame::MAX_FRAME_BYTES;
use crate::hello::PublicKey;

use super::{BrokerEndpoint, BrokerTrust, RendezvousError};

/// How long one broker exchange may take, from connect to final byte.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Send one request and read one response.
pub(super) async fn request(
    broker_url: &str,
    trust: &BrokerTrust,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    request_timeout: Duration,
) -> Result<(u16, Vec<u8>), RendezvousError> {
    let endpoint = BrokerEndpoint::parse_trusted(broker_url, trust)?;
    let pins = pins_for(&endpoint, trust)?;
    let authority = endpoint.authority();
    let host = host_of(&authority);
    let tls = endpoint.origin.scheme_str() == Some("https");
    tokio::time::timeout(request_timeout, async {
        let stream = TcpStream::connect(&authority).await?;
        if tls {
            let config = endpoint::rustls_client_config_pins(&pins, b"http/1.1")
                .map_err(|error| RendezvousError::Tls(error.to_string()))?;
            let connector = TlsConnector::from(Arc::new(config));
            let server_name = ServerName::try_from(host).map_err(|error| {
                RendezvousError::Tls(format!("the broker host is not a TLS server name: {error}"))
            })?;
            let mut stream = connector
                .connect(server_name, stream)
                .await
                .map_err(|error| {
                    if endpoint::is_pin_mismatch(&error) {
                        RendezvousError::PinMismatch
                    } else {
                        RendezvousError::Tls(error.to_string())
                    }
                })?;
            write_request(&mut stream, &authority, method, path, body).await
        } else {
            let mut stream = stream;
            write_request(&mut stream, &authority, method, path, body).await
        }
    })
    .await
    .map_err(|_| RendezvousError::Timeout)?
}

/// The keys a request to `endpoint` must verify against.
///
/// The configured trust decides when it has keys: a rotation trust is two keys, and the
/// URL can name at most one of them, so a URL pin is a cross-check rather than the set.
/// Without a trust the URL's own pin is the whole set (the legacy single-broker form).
pub(super) fn pins_for(
    endpoint: &BrokerEndpoint,
    trust: &BrokerTrust,
) -> Result<Vec<PublicKey>, RendezvousError> {
    match (endpoint.pin, trust.pins()) {
        (Some(url_pin), pins) if !pins.is_empty() && !pins.contains(&url_pin) => {
            Err(RendezvousError::BadUrl(
                "the broker URL pins one key and the configured trust another; a client may \
                 not show one key and accept a different one"
                    .to_owned(),
            ))
        }
        (Some(url_pin), []) => Ok(vec![url_pin]),
        (_, pins) => Ok(pins.to_vec()),
    }
}

/// The bare host of a `host:port` authority, without IPv6 brackets.
pub(super) fn host_of(authority: &str) -> String {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest
            .split_once(']')
            .map(|(host, _)| host)
            .unwrap_or(rest)
            .to_owned();
    }
    match authority.rsplit_once(':') {
        Some((host, _)) if !host.is_empty() => host.to_owned(),
        _ => authority.to_owned(),
    }
}

/// Write one HTTP/1.1 request and read its answer, over plain TCP or TLS over it.
async fn write_request<S>(
    stream: &mut S,
    authority: &str,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), RendezvousError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut head =
        format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n");
    if let Some(body) = body {
        use std::fmt::Write as _;
        head.push_str("Content-Type: application/json\r\n");
        write!(head, "Content-Length: {}\r\n", body.len())
            .expect("writing to a String cannot fail");
    }
    head.push_str("\r\n");

    stream.write_all(head.as_bytes()).await?;
    if let Some(body) = body {
        stream.write_all(body).await?;
    }
    stream.flush().await?;
    read_response(stream).await
}

/// Read one complete HTTP/1.x response.
///
/// The request says `Connection: close`, so reading to EOF is bounded and
/// simple; `Content-Length` and chunked bodies are both decoded. The whole
/// answer is capped at [`MAX_FRAME_BYTES`]: a broker that says more than a
/// frame is not one this client will buffer.
async fn read_response<S>(stream: &mut S) -> Result<(u16, Vec<u8>), RendezvousError>
where
    S: AsyncRead + Unpin,
{
    let mut raw = Vec::new();
    stream
        .take((MAX_FRAME_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .await?;
    if raw.len() > MAX_FRAME_BYTES {
        return Err(RendezvousError::Malformed(format!(
            "the broker's answer is larger than the {MAX_FRAME_BYTES}-byte cap"
        )));
    }

    let Some(header_end) = find_bytes(&raw, b"\r\n\r\n") else {
        return Err(RendezvousError::Malformed(
            "the broker's answer has no HTTP header terminator".to_owned(),
        ));
    };
    let head = std::str::from_utf8(&raw[..header_end]).map_err(|error| {
        RendezvousError::Malformed(format!("the broker's HTTP header is not UTF-8: {error}"))
    })?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let mut status_parts = status_line.split_whitespace();
    let version = status_parts.next();
    if !matches!(version, Some("HTTP/1.1") | Some("HTTP/1.0")) {
        return Err(RendezvousError::Malformed(format!(
            "the broker's status line does not start with an HTTP/1.x version: {status_line:?}"
        )));
    }
    let status = status_parts
        .next()
        .and_then(|text| text.parse::<u16>().ok())
        .ok_or_else(|| {
            RendezvousError::Malformed(format!(
                "the broker's status line carries no status code: {status_line:?}"
            ))
        })?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                let length = value.trim().parse::<usize>().map_err(|error| {
                    RendezvousError::Malformed(format!(
                        "the broker's content-length is not a number: {error}"
                    ))
                })?;
                content_length = Some(length);
            }
            "transfer-encoding" if value.to_ascii_lowercase().contains("chunked") => {
                chunked = true;
            }
            _ => {}
        }
    }

    let body = &raw[header_end + 4..];
    let body = if chunked {
        decode_chunked(body)?
    } else if let Some(length) = content_length {
        if body.len() < length {
            return Err(RendezvousError::Malformed(format!(
                "the broker announced {length} bytes but sent {}",
                body.len()
            )));
        }
        body[..length].to_vec()
    } else {
        body.to_vec()
    };
    Ok((status, body))
}

/// Decode an HTTP/1.1 chunked body.
fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, RendezvousError> {
    let mut decoded = Vec::new();
    let mut rest = body;
    loop {
        let Some(line_end) = find_bytes(rest, b"\r\n") else {
            return Err(RendezvousError::Malformed(
                "the broker's chunked body has no chunk-size line".to_owned(),
            ));
        };
        let size_text = std::str::from_utf8(&rest[..line_end]).map_err(|error| {
            RendezvousError::Malformed(format!("the broker's chunk size is not UTF-8: {error}"))
        })?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_text, 16).map_err(|error| {
            RendezvousError::Malformed(format!("the broker's chunk size is not hex: {error}"))
        })?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(decoded);
        }
        let Some(payload) = rest.get(..size) else {
            return Err(RendezvousError::Malformed(
                "the broker's chunk is shorter than its chunk size".to_owned(),
            ));
        };
        let Some(trailer) = rest.get(size..size + 2) else {
            return Err(RendezvousError::Malformed(
                "the broker's chunk has no terminating CRLF".to_owned(),
            ));
        };
        if trailer != b"\r\n" {
            return Err(RendezvousError::Malformed(
                "the broker's chunk does not end in CRLF".to_owned(),
            ));
        }
        decoded.extend_from_slice(payload);
        rest = &rest[size + 2..];
    }
}

/// The first occurrence of `needle` in `haystack`.
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The useful part of a broker error body, bounded.
pub(super) fn response_detail(body: &[u8]) -> String {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) {
        if let Some(detail) = value.get("detail").and_then(serde_json::Value::as_str) {
            return detail.chars().take(256).collect();
        }
        if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
            return error.to_owned();
        }
    }
    String::from_utf8_lossy(body)
        .trim()
        .chars()
        .take(256)
        .collect()
}
