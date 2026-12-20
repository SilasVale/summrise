//! A small HTTP client: the app speaks HTTP, so the test does too.

use super::*;

/// Read bound for one local page-door tool call (`POST /api/local/mcp`).
///
/// `browser.shutdown` answers only after the device lists the live targets (bounded by 10 s),
/// drains the page closes (2 s), kills the browser tree and removes its profile directory; under
/// load that genuinely takes longer than the 5 s a `/api/state` read gets. The docs-only CI run on
/// 2026-12-20 timed out here (`os error 10060`) while other lifecycle tests were loading the same
/// runner, and the rerun passed on the identical commit. 60 s matches the device's own Chrome
/// readiness bound and still fails a real hang inside the step budget.
const PAGE_DOOR_READ_TIMEOUT: Duration = Duration::from_secs(60);

/// `GET <path>` on loopback, returning `(status, body)`. `Connection: close` keeps the read simple:
/// every response here carries `Content-Length` (a `Json` body), so no chunked decoder is needed.
pub(crate) fn http_get(
    port: u16,
    path: &str,
    token: Option<&str>,
) -> Result<(u16, String), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("set the read timeout: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("set the write timeout: {error}"))?;

    let authorization = token
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{authorization}Connection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write the request: {error}"))?;

    read_response(&mut stream)
}

/// `POST <path>` with a JSON body on loopback, returning `(status, body)`. `Origin` is the local
/// page's same-origin proof for its `/api/local/...` routes. `Connection: close` keeps the read
/// simple like [`http_get`].
pub(crate) fn http_post_json(
    port: u16,
    path: &str,
    origin: &str,
    body: &str,
) -> Result<(u16, String), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
    stream
        .set_read_timeout(Some(PAGE_DOOR_READ_TIMEOUT))
        .map_err(|error| format!("set the read timeout: {error}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| format!("set the write timeout: {error}"))?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: {origin}\r\n\
         Sec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|error| format!("write the request: {error}"))?;
    read_response(&mut stream)
}

/// Read one HTTP/1.1 response whose body is length-delimited or closed at EOF.
fn read_response(stream: &mut TcpStream) -> Result<(u16, String), String> {
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|error| format!("read the response: {error}"))?;
    let response = String::from_utf8_lossy(&raw);
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("the response has no header/body separator: {response:?}"))?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|status| status.parse::<u16>().ok())
        .ok_or_else(|| format!("the response has no status line: {head:?}"))?;
    Ok((status, body.to_owned()))
}

/// One `/api/health` probe, as a document.
pub(crate) fn probe_health(port: u16) -> Result<Value, String> {
    match http_get(port, "/api/health", None)? {
        (200, body) => serde_json::from_str(&body)
            .map_err(|error| format!("health is not JSON ({error}): {body:?}")),
        (status, body) => Err(format!("/api/health answered {status}: {body:?}")),
    }
}

/// Read and judge the health document against the release version the launcher passed. Returns the
/// pid so a restart can be told from the old app.
pub(crate) fn assert_health(health: &Value, expected_version: &str) -> u32 {
    assert_eq!(
        health["status"].as_str(),
        Some("ok"),
        "the health document: {health}"
    );
    assert_eq!(
        health["version"].as_str(),
        Some(expected_version),
        "health must report the release version from the launcher's argv: {health}"
    );
    let pid = health["pid"]
        .as_u64()
        .unwrap_or_else(|| panic!("health has no numeric pid: {health}"));
    assert!(
        pid > 0 && pid <= u32::MAX as u64,
        "health's pid is a process id: {health}"
    );
    pid as u32
}
