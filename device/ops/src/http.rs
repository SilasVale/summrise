//! WinHTTP primitives: `http get|post`, `http wait`, `download`, plus the raw fetch used by
//! `page check`, `inspect`, `update` and `operator`.
//!
//! URLs are parsed with the `url` crate; only `http` and `https` are accepted. Loopback requests
//! bypass proxies (`WINHTTP_ACCESS_TYPE_NO_PROXY`); other hosts use WinHTTP's automatic proxy
//! configuration (falling back to the default proxy on older Windows). Response bodies are capped
//! at 1 MiB for `http get|post` unless `--out` streams to a temporary file that is renamed over the
//! target; `download` streams while hashing and verifies the SHA-256 pin before the rename. JSON is
//! parsed when the content type looks like JSON or the body parses as a JSON object/array.

use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
use serde_json::json;
use serde_json::{Map, Value};
use url::Url;

#[cfg(windows)]
use crate::error::ok;
use crate::error::{CliError, CliResult};
use crate::fsops::parse_sha256_pin;

/// Default `http get|post`/`--timeout-ms`.
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Default `download --timeout-ms` (matches the old 600 s Setup download).
pub const DEFAULT_DOWNLOAD_TIMEOUT_MS: u64 = 600_000;
/// `http get|post` body cap without `--out`.
pub const BODY_CAP: usize = 1_048_576;
/// The largest body `page check`/`inspect --page` will read to evaluate markers.
pub const PAGE_BODY_CAP: usize = 16 * 1024 * 1024;
/// The largest JSON body `http wait` reads to find `version`.
pub const WAIT_BODY_CAP: usize = 256 * 1024;
/// Default `http wait --timeout-ms` and `--interval-ms`.
pub const WAIT_DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const WAIT_DEFAULT_INTERVAL_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
        }
    }
}

/// One `http get|post` request.
pub struct HttpCommand {
    pub method: HttpMethod,
    pub url: String,
    pub origin: Option<String>,
    pub headers: Vec<String>,
    pub json: Option<String>,
    pub body_file: Option<PathBuf>,
    pub timeout_ms: u64,
    pub out: Option<PathBuf>,
}

/// The raw response the composite commands use.
pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub truncated: bool,
}

/// Parsed URL pieces WinHTTP needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlParts {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
    pub secure: bool,
    pub loopback: bool,
}

/// Parse and validate a URL for WinHTTP: `http`/`https` with a host, a default port, and the
/// path+query object name.
pub fn url_parts(url: &str) -> CliResult<UrlParts> {
    let parsed = Url::parse(url).map_err(|error| {
        CliError::usage("invalid_url", format!("cannot parse URL {url:?}: {error}"))
    })?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(CliError::usage(
            "unsupported_scheme",
            format!("URL scheme {scheme:?} is not supported; use http or https"),
        ));
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| CliError::usage("invalid_url", format!("URL {url:?} has no host")))?
        .to_owned();
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });
    let mut path_and_query = parsed.path().to_owned();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(query) = parsed.query() {
        path_and_query.push('?');
        path_and_query.push_str(query);
    }
    let host_lower = host.to_ascii_lowercase();
    let loopback = matches!(
        host_lower.as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    );
    Ok(UrlParts {
        secure: scheme == "https",
        scheme,
        host,
        port,
        path_and_query,
        loopback,
    })
}

/// Parse one `--header K: V` value. The name must be non-empty and neither name nor value may
/// contain CR/LF (header injection would otherwise be possible through a CLI value).
pub fn parse_header(raw: &str) -> CliResult<(String, String)> {
    let (name, value) = raw.split_once(':').ok_or_else(|| {
        CliError::usage(
            "invalid_header",
            format!("--header must be K:V, got {raw:?}"),
        )
    })?;
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() || name.contains(['\r', '\n']) || value.contains(['\r', '\n']) {
        return Err(CliError::usage(
            "invalid_header",
            format!("--header {raw:?} is not a valid HTTP header"),
        ));
    }
    Ok((name.to_owned(), value.to_owned()))
}

/// Convert raw headers into the JSON object `http` reports (names lowercased; duplicates joined
/// with `, `).
pub fn headers_to_json(headers: &[(String, String)]) -> Value {
    let mut map = Map::new();
    for (name, value) in headers {
        let key = name.to_ascii_lowercase();
        match map.get_mut(&key) {
            Some(Value::String(existing)) => {
                existing.push_str(", ");
                existing.push_str(value);
            }
            _ => {
                map.insert(key, Value::String(value.clone()));
            }
        }
    }
    Value::Object(map)
}

/// Parse the raw CRLF header block WinHTTP returns into `(name, value)` pairs.
pub fn parse_raw_headers(raw: &str) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for line in raw.split("\r\n").skip(1) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if !name.is_empty() {
                headers.push((name.to_owned(), value.trim().to_owned()));
            }
        }
    }
    headers
}

#[cfg(windows)]
fn truncate_for_output(body: &[u8], limit: usize) -> String {
    let text = String::from_utf8_lossy(body).into_owned();
    if text.chars().count() <= limit {
        text
    } else {
        text.chars().take(limit).collect::<String>() + "…"
    }
}

/// `http get|post`.
pub fn http_command(command: &HttpCommand) -> CliResult<Value> {
    let user_headers: Vec<(String, String)> = command
        .headers
        .iter()
        .map(|raw| parse_header(raw))
        .collect::<CliResult<Vec<_>>>()?;
    if command.json.is_some() && command.body_file.is_some() {
        return Err(CliError::usage(
            "conflicting_body",
            "use either --json or --body-file, not both",
        ));
    }
    if command.method == HttpMethod::Get && (command.json.is_some() || command.body_file.is_some())
    {
        return Err(CliError::usage(
            "get_with_body",
            "http get does not take --json or --body-file; use http post",
        ));
    }
    if let Some(raw) = &command.json {
        // Validate --json on every platform so a malformed body is a usage error (exit 2) even on a
        // build where the request itself reports unsupported_platform.
        serde_json::from_str::<Value>(raw).map_err(|error| {
            CliError::usage("invalid_json", format!("--json is not valid JSON: {error}"))
        })?;
    }
    #[cfg(not(windows))]
    {
        let _ = (user_headers, command.out.as_ref());
        Err(CliError::unsupported("http"))
    }

    #[cfg(windows)]
    {
        // Body: --json is validated and sent as application/json; --body-file is sent as raw bytes;
        // POST without either sends an empty body.
        let mut content_type_json = false;
        let body: Option<Vec<u8>> = if let Some(raw) = &command.json {
            content_type_json = true;
            Some(raw.as_bytes().to_vec())
        } else if let Some(path) = &command.body_file {
            let bytes = std::fs::read(path).map_err(|error| {
                let message = format!("cannot read --body-file {}: {error}", path.display());
                if error.kind() == std::io::ErrorKind::NotFound {
                    CliError::refused("not_found", message)
                } else {
                    CliError::failure("io_error", message)
                }
            })?;
            Some(bytes)
        } else if command.method == HttpMethod::Post {
            Some(Vec::new())
        } else {
            None
        };
        let mut headers = user_headers;
        if content_type_json
            && !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        {
            headers.push(("Content-Type".to_owned(), "application/json".to_owned()));
        }
        let spec = RequestSpec {
            method: command.method.as_str(),
            url: &command.url,
            origin: command.origin.as_deref(),
            headers: &headers,
            body: body.as_deref(),
            timeout_ms: command.timeout_ms,
            max_body: BODY_CAP,
            out: command.out.as_deref(),
            sha256: false,
        };
        let response = execute(&spec)?;
        let headers_json = headers_to_json(&response.headers);
        if let Some(out_path) = &response.out_path {
            let mut document = Map::new();
            document.insert("status".into(), json!(response.status));
            document.insert("headers".into(), headers_json);
            document.insert("body_bytes".into(), json!(response.body_bytes));
            document.insert("body_truncated".into(), json!(response.truncated));
            document.insert("path".into(), json!(out_path.to_string_lossy()));
            document.insert("duration_ms".into(), json!(response.duration_ms));
            return Ok(ok(Value::Object(document)));
        }
        let content_type_json = response.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-type") && value.to_lowercase().contains("json")
        });
        let parsed: Option<Value> = if !response.truncated && !response.body.is_empty() {
            serde_json::from_slice(&response.body).ok()
        } else {
            None
        };
        let store_json = match &parsed {
            Some(value) => content_type_json || value.is_object() || value.is_array(),
            None => false,
        };
        let mut document = Map::new();
        document.insert("status".into(), json!(response.status));
        document.insert("headers".into(), headers_json);
        document.insert("body_bytes".into(), json!(response.body_bytes));
        if response.truncated {
            document.insert("body_truncated".into(), json!(true));
        }
        if store_json {
            document.insert("json".into(), parsed.unwrap_or(Value::Null));
        } else if !response.body.is_empty() {
            document.insert(
                "body".into(),
                json!(truncate_for_output(&response.body, 2_000_000)),
            );
        }
        Ok(ok(Value::Object(document)))
    }
}

/// A low-level fetch for the composite commands (`page`, `inspect`, `update`, `operator`).
pub fn fetch(
    method: &str,
    url: &str,
    origin: Option<&str>,
    headers: &[(String, String)],
    body: Option<&[u8]>,
    timeout_ms: u64,
    max_bytes: usize,
) -> CliResult<RawResponse> {
    #[cfg(not(windows))]
    {
        let _ = (method, url, origin, headers, body, timeout_ms, max_bytes);
        Err(CliError::unsupported("http"))
    }
    #[cfg(windows)]
    {
        let spec = RequestSpec {
            method,
            url,
            origin,
            headers,
            body,
            timeout_ms,
            max_body: max_bytes,
            out: None,
            sha256: false,
        };
        let response = execute(&spec)?;
        Ok(RawResponse {
            status: response.status,
            headers: response.headers,
            body: response.body,
            truncated: response.truncated,
        })
    }
}

/// `http wait --url URL [--expect-version V] [--expect-status 200] [--timeout-ms N]
/// [--interval-ms N]`: poll until the health endpoint answers the expected status and version.
pub fn wait(
    url: &str,
    expect_version: Option<&str>,
    expect_status: u16,
    timeout_ms: u64,
    interval_ms: u64,
) -> CliResult<Value> {
    #[cfg(not(windows))]
    {
        let _ = (url, expect_version, expect_status, timeout_ms, interval_ms);
        Err(CliError::unsupported("http wait"))
    }
    #[cfg(windows)]
    {
        use std::time::{Duration, Instant};
        let started = Instant::now();
        let deadline = started + Duration::from_millis(timeout_ms);
        let mut attempts: u32 = 0;
        let mut last_status: Option<u16> = None;
        let mut last_version: Option<String> = None;
        let mut last_error: Option<String>;
        loop {
            attempts = attempts.saturating_add(1);
            let remaining = deadline.saturating_duration_since(Instant::now());
            let per_request = if remaining.is_zero() {
                1_000
            } else {
                remaining.as_millis().clamp(1, 5_000) as u64
            };
            match fetch("GET", url, None, &[], None, per_request, WAIT_BODY_CAP) {
                Ok(response) => {
                    last_status = Some(response.status);
                    last_error = None;
                    let version = serde_json::from_slice::<Value>(&response.body)
                        .ok()
                        .and_then(|value| {
                            value
                                .get("version")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        });
                    last_version = version.clone();
                    let status_ok = response.status == expect_status;
                    let version_ok = match expect_version {
                        None => true,
                        Some(want) => version.as_deref() == Some(want),
                    };
                    if status_ok && version_ok {
                        return Ok(ok(json!({
                            "status": response.status,
                            "version": version,
                            "attempts": attempts,
                        })));
                    }
                }
                Err(error) => {
                    last_error = Some(error.message);
                }
            }
            if Instant::now() >= deadline {
                let detail = last_error.clone().unwrap_or_else(|| {
                    format!("last status {:?}, version {:?}", last_status, last_version)
                });
                return Err(CliError::failure(
                    "timeout",
                    format!("{url} did not answer status {expect_status} within {timeout_ms} ms ({detail})"),
                )
                .with_extra(json!({
                    "url": url,
                    "status": last_status,
                    "version": last_version,
                    "attempts": attempts,
                })));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            let sleep_ms = interval_ms.max(10).min(remaining.as_millis() as u64);
            if sleep_ms > 0 {
                std::thread::sleep(Duration::from_millis(sleep_ms));
            }
        }
    }
}

/// `download --url URL --out PATH --sha256 HEX [--timeout-ms N]`: stream to a temporary file,
/// verify the SHA-256, then rename over `PATH`. A mismatch removes the temporary file and exits 3
/// without leaving the unverified bytes at `PATH`.
pub fn download(url: &str, out: &Path, sha256: &str, timeout_ms: u64) -> CliResult<Value> {
    let pin = parse_sha256_pin(sha256)?;
    #[cfg(not(windows))]
    {
        let _ = (url, out, timeout_ms, &pin);
        Err(CliError::unsupported("download"))
    }
    #[cfg(windows)]
    {
        let spec = RequestSpec {
            method: "GET",
            url,
            origin: None,
            headers: &[],
            body: None,
            timeout_ms,
            max_body: 0,
            out: Some(out),
            sha256: true,
        };
        let response = execute(&spec)?;
        let status = response.status;
        if !(200..300).contains(&status) {
            let _ = std::fs::remove_file(out);
            return Err(CliError::refused(
                "http_status",
                format!("download of {url} answered HTTP {status}"),
            )
            .with_extra(json!({ "http": status, "status": status })));
        }
        let actual = response.sha256.clone().unwrap_or_default();
        if actual != pin {
            let _ = std::fs::remove_file(out);
            return Err(CliError::refused(
                "sha256_mismatch",
                format!(
                    "{} SHA-256 is {actual}, not the pinned {pin}; the file was not kept",
                    out.display()
                ),
            )
            .with_extra(json!({
                "expected": pin,
                "actual": actual,
                "bytes": response.body_bytes,
                "status": status,
            })));
        }
        Ok(ok(json!({
            "path": out.to_string_lossy(),
            "bytes": response.body_bytes,
            "sha256": actual,
            "duration_ms": response.duration_ms,
            "status": status,
        })))
    }
}

#[cfg(windows)]
struct RequestSpec<'a> {
    method: &'a str,
    url: &'a str,
    origin: Option<&'a str>,
    headers: &'a [(String, String)],
    body: Option<&'a [u8]>,
    timeout_ms: u64,
    max_body: usize,
    out: Option<&'a Path>,
    sha256: bool,
}

#[cfg(windows)]
struct EngineResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    body_bytes: u64,
    truncated: bool,
    out_path: Option<PathBuf>,
    sha256: Option<String>,
    duration_ms: u64,
}

#[cfg(windows)]
mod winhttp_impl {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::ptr;
    use std::time::Instant;

    use sha2::{Digest, Sha256};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::GetLastError;
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
        WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
        WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_QUERY_STATUS_CODE,
    };

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(context: &str) -> CliError {
        let code = unsafe { GetLastError() };
        let message = std::io::Error::from_raw_os_error(code.0 as i32).to_string();
        CliError::failure(
            "http_error",
            format!("{context} failed (Win32 {}: {message})", code.0),
        )
    }

    struct Handle(*mut core::ffi::c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    /// A temporary file that removes itself unless it was renamed over the target.
    struct TempFile {
        temp: PathBuf,
        target: PathBuf,
        armed: bool,
    }

    impl TempFile {
        fn create(target: &Path) -> CliResult<(Self, File)> {
            let parent = target
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty());
            let file_name = target
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "download.bin".to_owned());
            let temp_name = format!(".{file_name}.tmp-{}", std::process::id());
            let temp = match parent {
                Some(parent) => parent.join(&temp_name),
                None => PathBuf::from(&temp_name),
            };
            let file = File::create(&temp).map_err(|error| {
                let message = format!("cannot create {}: {error}", temp.display());
                if error.kind() == std::io::ErrorKind::NotFound {
                    CliError::failure("io_error", message)
                } else {
                    CliError::failure("io_error", message)
                }
            })?;
            Ok((
                TempFile {
                    temp,
                    target: target.to_path_buf(),
                    armed: true,
                },
                file,
            ))
        }

        fn commit(mut self) -> CliResult<PathBuf> {
            let target = self.target.clone();
            std::fs::rename(&self.temp, &self.target).map_err(|error| {
                CliError::failure(
                    "io_error",
                    format!(
                        "cannot move {} to {}: {error}",
                        self.temp.display(),
                        self.target.display()
                    ),
                )
            })?;
            self.armed = false;
            Ok(target)
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.temp);
            }
        }
    }

    fn open_session(parts: &UrlParts, timeout_ms: u64) -> CliResult<Handle> {
        let timeout = timeout_ms.clamp(1, i32::MAX as u64) as i32;
        let access = if parts.loopback {
            WINHTTP_ACCESS_TYPE_NO_PROXY
        } else {
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY
        };
        let mut session = unsafe {
            WinHttpOpen(
                w!("summrise-ops"),
                access,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session.is_null() && !parts.loopback {
            session = unsafe {
                WinHttpOpen(
                    w!("summrise-ops"),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            };
        }
        if session.is_null() {
            return Err(last_error("WinHttpOpen"));
        }
        let session = Handle(session);
        unsafe { WinHttpSetTimeouts(session.0, timeout, timeout, timeout, timeout) }.map_err(
            |error| CliError::failure("http_error", format!("WinHttpSetTimeouts: {error}")),
        )?;
        Ok(session)
    }

    fn query_status(request: &Handle) -> CliResult<u16> {
        let mut status: u32 = 0;
        let mut length = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut core::ffi::c_void),
                &mut length,
                ptr::null_mut(),
            )
        }
        .map_err(|error| {
            CliError::failure(
                "http_error",
                format!("WinHttpQueryHeaders(status): {error}"),
            )
        })?;
        Ok(status as u16)
    }

    fn query_raw_headers(request: &Handle) -> Vec<(String, String)> {
        let mut length: u32 = 0;
        let _ = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_RAW_HEADERS_CRLF,
                PCWSTR::null(),
                None,
                &mut length,
                ptr::null_mut(),
            )
        };
        if length == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u16; (length as usize / 2) + 2];
        let mut size = (buffer.len() * 2) as u32;
        let result = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_RAW_HEADERS_CRLF,
                PCWSTR::null(),
                Some(buffer.as_mut_ptr() as *mut core::ffi::c_void),
                &mut size,
                ptr::null_mut(),
            )
        };
        if result.is_err() {
            return Vec::new();
        }
        let units = ((size as usize) / 2).min(buffer.len());
        let end = buffer[..units]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(units);
        let raw = String::from_utf16_lossy(&buffer[..end]);
        parse_raw_headers(&raw)
    }

    pub(super) fn execute(spec: &RequestSpec<'_>) -> CliResult<EngineResponse> {
        let started = Instant::now();
        let parts = url_parts(spec.url)?;
        let session = open_session(&parts, spec.timeout_ms)?;
        let host_wide = wide_null(&parts.host);
        let connect = unsafe {
            WinHttpConnect(
                session.0,
                PCWSTR::from_raw(host_wide.as_ptr()),
                parts.port,
                0,
            )
        };
        if connect.is_null() {
            return Err(last_error("WinHttpConnect"));
        }
        let connect = Handle(connect);
        let verb_wide = wide_null(spec.method);
        let object_wide = wide_null(&parts.path_and_query);
        let flags = if parts.secure {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                PCWSTR::from_raw(verb_wide.as_ptr()),
                PCWSTR::from_raw(object_wide.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                ptr::null(),
                flags,
            )
        };
        if request.is_null() {
            return Err(last_error("WinHttpOpenRequest"));
        }
        let request = Handle(request);

        // Headers: Origin (when asked) first, then the caller's headers with REPLACE so an explicit
        // --header wins over a default.
        let mut header_lines: Vec<String> = Vec::new();
        if let Some(origin) = spec.origin {
            header_lines.push(format!("Origin: {origin}\r\n"));
        }
        for (name, value) in spec.headers {
            header_lines.push(format!("{name}: {value}\r\n"));
        }
        let add_flags = WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE;
        for line in &header_lines {
            let wide: Vec<u16> = line.encode_utf16().collect();
            unsafe { WinHttpAddRequestHeaders(request.0, &wide, add_flags) }.map_err(|error| {
                CliError::failure("http_error", format!("WinHttpAddRequestHeaders: {error}"))
            })?;
        }

        let (body_ptr, body_len) = match spec.body {
            Some(body) if !body.is_empty() => (
                Some(body.as_ptr() as *const core::ffi::c_void),
                body.len() as u32,
            ),
            _ => (None, 0u32),
        };
        unsafe { WinHttpSendRequest(request.0, None, body_ptr, body_len, body_len, 0) }.map_err(
            |error| CliError::failure("http_error", format!("WinHttpSendRequest: {error}")),
        )?;
        unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) }.map_err(|error| {
            CliError::failure("http_error", format!("WinHttpReceiveResponse: {error}"))
        })?;

        let status = query_status(&request)?;
        let headers = query_raw_headers(&request);

        // Stream the body, either to a temporary file (renamed on success) or into a capped buffer.
        let mut out_guard: Option<TempFile> = None;
        let mut out_file: Option<File> = None;
        if let Some(target) = spec.out {
            let (guard, file) = TempFile::create(target)?;
            out_guard = Some(guard);
            out_file = Some(file);
        }
        let mut hasher = if spec.sha256 {
            Some(Sha256::new())
        } else {
            None
        };
        let mut body: Vec<u8> = Vec::new();
        let mut body_bytes: u64 = 0;
        let mut truncated = false;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut available: u32 = 0;
            unsafe { WinHttpQueryDataAvailable(request.0, &mut available) }.map_err(|error| {
                CliError::failure("http_error", format!("WinHttpQueryDataAvailable: {error}"))
            })?;
            if available == 0 {
                break;
            }
            let want = (available as usize).min(chunk.len());
            let mut read: u32 = 0;
            unsafe {
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut core::ffi::c_void,
                    want as u32,
                    &mut read,
                )
            }
            .map_err(|error| {
                CliError::failure("http_error", format!("WinHttpReadData: {error}"))
            })?;
            if read == 0 {
                break;
            }
            let data = &chunk[..read as usize];
            if let Some(hasher) = hasher.as_mut() {
                hasher.update(data);
            }
            if let Some(file) = out_file.as_mut() {
                file.write_all(data).map_err(|error| {
                    CliError::failure("io_error", format!("cannot write download: {error}"))
                })?;
                body_bytes += data.len() as u64;
            } else {
                let remaining = spec.max_body.saturating_sub(body.len());
                if remaining == 0 {
                    truncated = true;
                    break;
                }
                let take = remaining.min(data.len());
                body.extend_from_slice(&data[..take]);
                body_bytes += take as u64;
                if take < data.len() {
                    truncated = true;
                    break;
                }
            }
        }
        let sha256 = hasher.map(|hasher| {
            let digest = hasher.finalize();
            let mut text = String::with_capacity(64);
            for byte in digest {
                text.push_str(&format!("{byte:02x}"));
            }
            text
        });
        let out_path = if let Some(mut file) = out_file.take() {
            file.flush().map_err(|error| {
                CliError::failure("io_error", format!("cannot flush download: {error}"))
            })?;
            let _ = file.sync_all();
            drop(file);
            let guard = out_guard.take();
            Some(match guard {
                Some(guard) => guard.commit()?,
                None => {
                    return Err(CliError::failure(
                        "io_error",
                        "missing temporary file guard",
                    ))
                }
            })
        } else {
            None
        };
        Ok(EngineResponse {
            status,
            headers,
            body,
            body_bytes,
            truncated,
            out_path,
            sha256,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    }
}

#[cfg(windows)]
use winhttp_impl::execute;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_parts_parse_loopback_and_https() {
        let local = url_parts("http://127.0.0.1:18080/health").unwrap();
        assert_eq!(local.scheme, "http");
        assert_eq!(local.host, "127.0.0.1");
        assert_eq!(local.port, 18080);
        assert_eq!(local.path_and_query, "/health");
        assert!(local.loopback);
        assert!(!local.secure);

        let https = url_parts("https://console.saisi.online/installers/a.exe?x=1#frag").unwrap();
        assert_eq!(https.scheme, "https");
        assert_eq!(https.host, "console.saisi.online");
        assert_eq!(https.port, 443);
        assert_eq!(https.path_and_query, "/installers/a.exe?x=1");
        assert!(!https.loopback);
        assert!(https.secure);

        let bare = url_parts("http://localhost").unwrap();
        assert_eq!(bare.path_and_query, "/");
        assert_eq!(bare.port, 80);
        assert!(bare.loopback);
    }

    #[test]
    fn bad_urls_are_usage_errors() {
        assert_eq!(url_parts("not a url").unwrap_err().exit, 2);
        assert_eq!(url_parts("ftp://example.com/x").unwrap_err().exit, 2);
        assert_eq!(url_parts("file:///C:/x").unwrap_err().exit, 2);
    }

    #[test]
    fn headers_parse_and_serialize() {
        assert_eq!(
            parse_header("X-Test: a:b").unwrap(),
            ("X-Test".to_owned(), "a:b".to_owned())
        );
        assert_eq!(parse_header("NoColon").unwrap_err().exit, 2);
        assert_eq!(parse_header(": v").unwrap_err().exit, 2);
        assert_eq!(parse_header("A: b\r\nInjected: c").unwrap_err().exit, 2);

        let json = headers_to_json(&[
            ("Content-Type".into(), "application/json".into()),
            ("Set-Cookie".into(), "a=1".into()),
            ("set-cookie".into(), "b=2".into()),
        ]);
        assert_eq!(json["content-type"], json!("application/json"));
        assert_eq!(json["set-cookie"], json!("a=1, b=2"));
    }

    #[test]
    fn raw_header_block_is_parsed() {
        let raw = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 12\r\n\r\n";
        let headers = parse_raw_headers(raw);
        assert_eq!(
            headers,
            vec![
                ("Content-Type".to_owned(), "application/json".to_owned()),
                ("Content-Length".to_owned(), "12".to_owned()),
            ]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_http_is_unsupported() {
        let command = HttpCommand {
            method: HttpMethod::Get,
            url: "http://127.0.0.1:18080/health".into(),
            origin: None,
            headers: vec![],
            json: None,
            body_file: None,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            out: None,
        };
        assert_eq!(
            http_command(&command).unwrap_err().code,
            "unsupported_platform"
        );
        assert_eq!(
            wait("http://127.0.0.1:1/health", None, 200, 100, 10)
                .unwrap_err()
                .code,
            "unsupported_platform"
        );
        assert_eq!(
            download(
                "http://127.0.0.1:1/x",
                Path::new("/tmp/x"),
                &"a".repeat(64),
                100
            )
            .unwrap_err()
            .code,
            "unsupported_platform"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn usage_errors_are_checked_before_the_platform() {
        let mut command = HttpCommand {
            method: HttpMethod::Post,
            url: "http://127.0.0.1:1/x".into(),
            origin: None,
            headers: vec!["bad-header".into()],
            json: None,
            body_file: None,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            out: None,
        };
        assert_eq!(http_command(&command).unwrap_err().exit, 2);
        command.headers = vec![];
        command.json = Some("{bad".into());
        assert_eq!(http_command(&command).unwrap_err().exit, 2);
        command.json = None;
        command.body_file = Some(PathBuf::from("/nonexistent/body.json"));
        command.method = HttpMethod::Get;
        assert_eq!(http_command(&command).unwrap_err().exit, 2);
    }
}
