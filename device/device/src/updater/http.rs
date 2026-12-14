//! The HTTP layer of the downloader: bounded clients, the redirect policy, URL rules,
//! the revocation-list fetch, and capped body reads. One client configuration serves the
//! document, the list and the artifact, so the timeouts in [`super::UpdateConfig`] are
//! the same facts everywhere; a redirect must stay on the original host and scheme.

use std::fmt;

use ed25519_dalek::VerifyingKey;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use summrise_release::Revocations;

use super::{UpdateConfig, UpdateError};

/// Why the redirect policy stopped a request.
///
/// The policy runs inside `reqwest`; its error comes back as a `reqwest::Error` whose source is this
/// value, so [`map_http_error`] can name the limit, the scheme or the host instead of reporting an
/// opaque transport failure.
#[derive(Debug)]
enum RedirectRefusal {
    /// The chain was longer than the configured cap.
    TooMany(u8),
    /// The next URL changed the scheme.
    Scheme(String),
    /// The next URL changed the host.
    Host {
        /// The host the request started on.
        from: String,
        /// The host the redirect named.
        to: String,
    },
}

impl fmt::Display for RedirectRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RedirectRefusal::TooMany(max) => {
                write!(f, "the release URL redirected more than {max} times")
            }
            RedirectRefusal::Scheme(scheme) => write!(
                f,
                "the release URL redirected to the {scheme:?} scheme, not the scheme it started on"
            ),
            RedirectRefusal::Host { from, to } => write!(
                f,
                "the release URL redirected from host {from} to a different host {to}"
            ),
        }
    }
}

impl std::error::Error for RedirectRefusal {}

/// Recover this crate's typed redirect refusal from a `reqwest::Error`, if that is what it was.
fn map_http_error(error: reqwest::Error) -> UpdateError {
    if error.is_redirect() {
        if let Some(source) = std::error::Error::source(&error) {
            if let Some(refusal) = source.downcast_ref::<RedirectRefusal>() {
                return match refusal {
                    RedirectRefusal::TooMany(max) => UpdateError::TooManyRedirects(*max),
                    RedirectRefusal::Scheme(scheme) => UpdateError::RedirectScheme(scheme.clone()),
                    RedirectRefusal::Host { from, to } => UpdateError::RedirectHost {
                        from: from.clone(),
                        to: to.clone(),
                    },
                };
            }
        }
    }
    UpdateError::Http(error)
}

/// Build the one HTTP client both requests use, with the configured timeouts and redirect rule.
///
/// A redirect must keep the scheme and the host of the URL the request started on. A CDN may hand
/// off to another path on the same origin, but not to a foreign host and never from `https` to
/// `http`; the count is capped by [`UpdateConfig::max_redirects`]. A refusal is raised from inside
/// the policy so the error is typed rather than discovered after a hop was already taken.
pub(super) fn build_client(cfg: &UpdateConfig) -> Result<Client, UpdateError> {
    let max_redirects = cfg.max_redirects;
    let policy = Policy::custom(move |attempt| {
        match redirect_refusal(attempt.previous(), attempt.url(), max_redirects) {
            Some(refusal) => attempt.error(refusal),
            None => attempt.follow(),
        }
    });

    Client::builder()
        .connect_timeout(cfg.connect_timeout)
        .timeout(cfg.total_timeout)
        .redirect(policy)
        .build()
        .map_err(UpdateError::Http)
}

/// The pack host serves the pinned zip through a CDN on another host (`registry.npmmirror.com`
/// → `cdn.npmmirror.com`). The release client's same-host rule would refuse that hop and turn a
/// healthy pack into `Missing`; the pack's trust boundary is the pinned zip *digest*, verified
/// before a single byte is unpacked, not the host that served it. A scheme change and a chain
/// longer than the configured cap are still refused.
fn pack_redirect_refusal(
    previous: &[Url],
    next: &Url,
    max_redirects: u8,
) -> Option<RedirectRefusal> {
    if previous.len() > usize::from(max_redirects) {
        return Some(RedirectRefusal::TooMany(max_redirects));
    }
    let origin = previous.first()?;
    if next.scheme() != origin.scheme() {
        return Some(RedirectRefusal::Scheme(next.scheme().to_owned()));
    }
    None
}

/// The pack client: same timeouts as the release client, but with the CDN redirect above.
pub(super) fn build_pack_client(cfg: &UpdateConfig) -> Result<Client, UpdateError> {
    let max_redirects = cfg.max_redirects;
    let policy = Policy::custom(move |attempt| {
        match pack_redirect_refusal(attempt.previous(), attempt.url(), max_redirects) {
            Some(refusal) => attempt.error(refusal),
            None => attempt.follow(),
        }
    });
    Client::builder()
        .connect_timeout(cfg.connect_timeout)
        .timeout(cfg.total_timeout)
        .redirect(policy)
        .build()
        .map_err(UpdateError::Http)
}

/// The redirect rule, separated from `reqwest` so it can be tested without a TLS server.
///
/// `previous` is the chain so far and includes the URL the request started on; `next` is the
/// redirect target. The first URL is the origin every later URL is compared against.
fn redirect_refusal(previous: &[Url], next: &Url, max_redirects: u8) -> Option<RedirectRefusal> {
    if previous.len() > usize::from(max_redirects) {
        return Some(RedirectRefusal::TooMany(max_redirects));
    }
    let origin = previous.first()?;
    if next.scheme() != origin.scheme() {
        return Some(RedirectRefusal::Scheme(next.scheme().to_owned()));
    }
    let from = origin.host_str().unwrap_or_default();
    let to = next.host_str().unwrap_or_default();
    if to != from {
        return Some(RedirectRefusal::Host {
            from: from.to_owned(),
            to: to.to_owned(),
        });
    }
    None
}

/// Parse a URL this device is allowed to fetch: absolute, https unless loopback, with a host.
pub(crate) fn http_url(text: &str, allow_plaintext: bool) -> Result<Url, UpdateError> {
    let parsed = match summrise_release::parse_release_url(text) {
        Ok(url) => url,
        Err(_) if allow_plaintext => {
            let url = Url::parse(text).map_err(|_| UpdateError::InvalidUrl(text.to_owned()))?;
            if url.scheme() != "http" {
                return Err(UpdateError::InvalidUrl(text.to_owned()));
            }
            url
        }
        Err(_) => return Err(UpdateError::InvalidUrl(text.to_owned())),
    };
    // The shape the strict rule enforces still applies: an absolute address with a host and no
    // userinfo, query or fragment.
    if parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(UpdateError::InvalidUrl(text.to_owned()));
    }
    Ok(parsed)
}

/// The default list URL: `revocations.json` in the artifact URL's directory.
///
/// `Url::join` replaces the artifact's last path segment, keeps the scheme and host (including the
/// loopback-http exception), and drops any query or fragment. The result is then fetched with the
/// same client, redirect rule and byte cap as the document, exactly as if the operator had passed it
/// with `--revocations`.
pub(super) fn sibling_revocations_url(
    artifact_url: &str,
    allow_plaintext: bool,
) -> Result<Url, UpdateError> {
    let artifact = http_url(artifact_url, allow_plaintext)?;
    artifact
        .join("revocations.json")
        .map_err(|_| UpdateError::InvalidUrl(artifact_url.to_owned()))
}

/// Whether the list's fetch means "not published": a 404 (no object) or a 403 (no GET permission
/// on the absent key). Every other non-2xx is a real failure, not an absence.
fn is_missing_revocations(error: &UpdateError) -> bool {
    matches!(
        error,
        UpdateError::NotFound(_) | UpdateError::Status { status: 403, .. }
    )
}

/// Fetch and verify the revocation list, treating a 403 or 404 as "nothing revoked".
///
/// A missing list is logged and the update continues: most releases have nothing withdrawn. Both
/// statuses are the absence of the object in practice: an object store answers 404 for a missing key
/// and 403 when it will not GET one. Every other non-2xx (a 5xx, a 429, a bad redirect) is a hard
/// failure with the status in the error. A body that is present but unreadable, too large, badly
/// signed, stale or malformed is returned as an error and the caller stages nothing — a broken list
/// is not the same fact as no list.
pub(super) async fn fetch_revocations(
    client: &Client,
    url: &Url,
    cfg: &UpdateConfig,
    pubkey: &VerifyingKey,
) -> Result<Option<Revocations>, UpdateError> {
    let body = match get_body(
        client,
        url,
        cfg.max_document_bytes,
        UpdateError::RevocationsTooLarge,
    )
    .await
    {
        Ok(body) => body,
        Err(error) if is_missing_revocations(&error) => {
            eprintln!(
                "summrise-device: no revocations list at {url}; treating the release as not revoked"
            );
            return Ok(None);
        }
        Err(error) => return Err(error),
    };

    let list: Revocations = serde_json::from_slice(&body).map_err(UpdateError::RevocationsParse)?;
    list.verify(pubkey).map_err(UpdateError::Revocations)?;
    Ok(Some(list))
}

/// GET `url`, refuse any non-success status, and read the body up to `limit` bytes.
///
/// The cap is applied while the body is read, not to a buffer that was already accumulated. A
/// declared content length over the cap is refused before the first byte; a chunked body is refused
/// as soon as the next chunk would cross the cap. `over` names the error for the caller's cap.
pub(super) async fn get_body(
    client: &Client,
    url: &Url,
    limit: u64,
    over: fn(u64) -> UpdateError,
) -> Result<Vec<u8>, UpdateError> {
    let mut response = client
        .get(url.clone())
        .send()
        .await
        .map_err(map_http_error)?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Err(UpdateError::NotFound(url.to_string()));
    }
    if !status.is_success() {
        return Err(UpdateError::Status {
            url: url.to_string(),
            status: status.as_u16(),
        });
    }
    if let Some(length) = response.content_length() {
        if length > limit {
            return Err(over(limit));
        }
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(UpdateError::Http)? {
        let next = body.len() as u64 + chunk.len() as u64;
        if next > limit {
            return Err(over(limit));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::time::Duration;

    use axum::extract::{Path as AxumPath, State};
    use axum::response::Redirect;
    use axum::{routing::get, Json, Router};
    use ed25519_dalek::SigningKey;
    use summrise_release::sign::{sign_document, SignRequest};
    use summrise_release::{Channel, ReleaseDocument};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::super::{check_update_with, CheckOutcome, ReinstallPolicy};
    use crate::test_support::TempDir;
    use crate::update;
    use crate::update::fixtures::TEST_SEED;

    #[test]
    fn pack_redirects_follow_the_cdn_but_refuse_a_scheme_downgrade() {
        let origin = Url::parse("https://registry.npmmirror.com/pack.zip").unwrap();
        let cdn = Url::parse("https://cdn.npmmirror.com/binaries/pack.zip").unwrap();
        assert!(pack_redirect_refusal(std::slice::from_ref(&origin), &cdn, 5).is_none());
        let downgrade = Url::parse("http://cdn.npmmirror.com/binaries/pack.zip").unwrap();
        assert!(matches!(
            pack_redirect_refusal(std::slice::from_ref(&origin), &downgrade, 5),
            Some(RedirectRefusal::Scheme(_))
        ));
        assert!(matches!(
            pack_redirect_refusal(&[origin], &cdn, 0),
            Some(RedirectRefusal::TooMany(0))
        ));
    }

    /// The pack fetcher never guesses a URL: a malformed pin is refused before any request.

    async fn serve_document(document: ReleaseDocument) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let app = Router::new().route(
            "/release.json",
            get(move || {
                let document = document.clone();
                async move { Json(document) }
            }),
        );
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("{base}/release.json"), handle)
    }

    /// Stream a chunked body larger than any cap, one chunk at a time, and report how many body
    /// bytes the server actually wrote before the client closed the connection.
    ///
    /// The pause between chunks is what makes the count meaningful: a client that reads the whole
    /// body lets the server write all of it, while a client that refuses at the cap closes the
    /// socket and the next write fails long before `total` is reached.

    async fn serve_streaming_body(total: usize) -> (String, tokio::task::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("an address");
        let handle = tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return 0;
            };
            // Read the request before answering it. A socket closed with unread request bytes is
            // reset by the kernel, and that reset can discard the response the client has not read
            // yet; reading first makes the close a FIN and the test measure the cap, not TCP.
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => return 0,
                    Ok(read) => request.extend_from_slice(&buffer[..read]),
                }
            }
            if socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                      transfer-encoding: chunked\r\nconnection: close\r\n\r\n",
                )
                .await
                .is_err()
            {
                return 0;
            }
            let chunk = vec![b'x'; 8 * 1024];
            let mut written = 0;
            while written < total {
                let frame = format!("{:x}\r\n", chunk.len());
                if socket.write_all(frame.as_bytes()).await.is_err()
                    || socket.write_all(&chunk).await.is_err()
                    || socket.write_all(b"\r\n").await.is_err()
                {
                    break;
                }
                written += chunk.len();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            written
        });
        (format!("http://{address}/stream"), handle)
    }

    /// The redirect chain's shared state: the port to return to, and how many hops it has.

    #[derive(Clone, Copy)]
    struct HopState {
        port: u16,
        redirects: u8,
        cross_host: bool,
    }

    /// One link of a chain that changes host (or not) and then lands on the document.
    async fn hop(AxumPath(step): AxumPath<u8>, State(state): State<HopState>) -> Redirect {
        if step >= state.redirects {
            return Redirect::temporary(&format!("http://127.0.0.1:{}/release.json", state.port));
        }
        let host = if state.cross_host && step % 2 == 1 {
            "127.0.0.2"
        } else {
            "127.0.0.1"
        };
        Redirect::temporary(&format!("http://{host}:{}/hop/{}", state.port, step + 1))
    }

    /// Serve a document whose first URL is `/hop/1`; each hop changes host when `cross_host` is set,
    /// then lands on the document. `redirects` is both the number of hops and the number of redirects
    /// followed. `cross_host` is false on Windows, where 127.0.0.2 is not portable.
    async fn serve_redirects(
        key: &SigningKey,
        redirects: u8,
        artifact: Vec<u8>,
        cross_host: bool,
    ) -> (String, tokio::task::JoinHandle<()>) {
        // Binding every loopback address makes 127.0.0.1 and 127.0.0.2 the same server, so a
        // redirect can genuinely change the host. The portable path binds one address.
        let address = if cross_host {
            "0.0.0.0:0"
        } else {
            "127.0.0.1:0"
        };
        let listener = TcpListener::bind(address)
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("an address").port();
        let artifact_url = format!("http://127.0.0.1:{port}/artifact");
        let document = sign_document(
            key,
            &artifact,
            &SignRequest {
                version: "2.0.3",
                channel: Channel::Stable,
                artifact_url: &artifact_url,
                min_version: "2.0.0",
                issued_at_ms: summrise_release::now_ms(),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let app = Router::new()
            .route(
                "/release.json",
                get(move || {
                    let document = document.clone();
                    async move { Json(document) }
                }),
            )
            .route("/artifact", get(move || async move { artifact }))
            .route("/hop/:step", get(hop))
            .with_state(HopState {
                port,
                redirects,
                cross_host,
            });
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://127.0.0.1:{port}/hop/1"), handle)
    }

    #[tokio::test]
    async fn a_document_over_the_cap_is_refused_while_reading() {
        let dir = TempDir::new("check-update-document-cap");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (url, server) = serve_streaming_body(2 * 1024 * 1024).await;
        let cfg = UpdateConfig {
            max_document_bytes: 4 * 1024,
            ..UpdateConfig::default()
        };

        let result = tokio::time::timeout(
            Duration::from_secs(10),
            check_update_with(
                &url,
                None,
                Channel::Stable,
                "2.0.2",
                &install,
                &cfg,
                ReinstallPolicy::default(),
                &key.verifying_key(),
            ),
        )
        .await
        .expect("a capped read does not wait for the whole body");

        assert!(
            matches!(result, Err(UpdateError::DocumentTooLarge(4096))),
            "{result:?}"
        );
        let written = tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("the streaming server stops")
            .expect("the streaming task did not panic");
        assert!(
            written < 512 * 1024,
            "the client must stop before the whole 2 MiB body is written; the server wrote {written} bytes"
        );
        assert!(!install.exists());
    }

    #[tokio::test]
    async fn an_artifact_over_the_cap_is_refused_while_reading() {
        let dir = TempDir::new("check-update-artifact-cap");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (artifact_url, server) = serve_streaming_body(2 * 1024 * 1024).await;
        let document = sign_document(
            &key,
            b"the bytes the document promises",
            &SignRequest {
                version: "2.0.3",
                channel: Channel::Stable,
                artifact_url: &artifact_url,
                min_version: "2.0.0",
                issued_at_ms: summrise_release::now_ms(),
                allow_plaintext: false,
            },
        )
        .expect("the fixture document signs");
        let (document_url, document_server) = serve_document(document).await;
        // The artifact's sibling would land on the streaming fixture, whose whole purpose is to
        // answer any GET with an oversized body. Point the list at the document server, which
        // answers 404 for everything but /release.json: "no list" is the point of this test.
        let no_list = document_url.replace("release.json", "revocations.json");
        let cfg = UpdateConfig {
            max_artifact_bytes: 4 * 1024,
            ..UpdateConfig::default()
        };

        let result = tokio::time::timeout(
            Duration::from_secs(10),
            check_update_with(
                &document_url,
                Some(&no_list),
                Channel::Stable,
                "2.0.2",
                &install,
                &cfg,
                ReinstallPolicy::default(),
                &key.verifying_key(),
            ),
        )
        .await
        .expect("a capped read does not wait for the whole body");

        assert!(
            matches!(result, Err(UpdateError::ArtifactTooLarge(4096))),
            "{result:?}"
        );
        let written = tokio::time::timeout(Duration::from_secs(10), server)
            .await
            .expect("the streaming server stops")
            .expect("the streaming task did not panic");
        assert!(
            written < 512 * 1024,
            "the client must stop before the whole 2 MiB body is written; the server wrote {written} bytes"
        );
        assert!(!install.exists());
        document_server.abort();
    }

    #[tokio::test]
    async fn same_host_redirects_are_followed_up_to_the_cap() {
        let dir = TempDir::new("check-update-redirects-same-host");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the release artifact".to_vec();
        let (url, server) = serve_redirects(&key, 3, artifact.clone(), false).await;
        let cfg = UpdateConfig {
            max_redirects: 3,
            ..UpdateConfig::default()
        };

        let outcome = check_update_with(
            &url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &cfg,
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await
        .expect("three redirects are within the cap");
        let CheckOutcome::Staged(staged) = outcome else {
            panic!("a newer release must stage, not report up to date: {outcome:?}");
        };

        assert_eq!(staged.version, "2.0.3");
        assert_eq!(
            fs::read(install.join(update::STAGED_EXE)).expect("the artifact is staged"),
            artifact
        );
        server.abort();
    }

    // 127.0.0.2 is not portable to Windows; the refusal is still the portable rule, so this test
    // proves it on the platform where the second loopback address exists.
    #[cfg(unix)]
    #[tokio::test]
    async fn redirects_to_another_host_are_refused() {
        let dir = TempDir::new("check-update-redirects-cross-host");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let artifact = b"the release artifact".to_vec();
        let (url, server) = serve_redirects(&key, 3, artifact, true).await;

        let result = check_update_with(
            &url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(
                result,
                Err(UpdateError::RedirectHost { ref from, ref to })
                    if from == "127.0.0.1" && to == "127.0.0.2"
            ),
            "{result:?}"
        );
        assert!(!install.exists());
        server.abort();
    }

    #[test]
    fn the_redirect_rule_keeps_the_origin_scheme_and_host() {
        let https = Url::parse("https://example.test/release.json").expect("a URL");
        let same = Url::parse("https://example.test/other.json").expect("a URL");
        let downgrade = Url::parse("http://example.test/release.json").expect("a URL");
        let foreign = Url::parse("https://cdn.example.test/release.json").expect("a URL");
        let previous = std::slice::from_ref(&https);

        assert!(redirect_refusal(previous, &same, 5).is_none());
        assert!(matches!(
            redirect_refusal(previous, &downgrade, 5),
            Some(RedirectRefusal::Scheme(ref scheme)) if scheme == "http"
        ));
        assert!(matches!(
            redirect_refusal(previous, &foreign, 5),
            Some(RedirectRefusal::Host { ref from, ref to })
                if from == "example.test" && to == "cdn.example.test"
        ));
        assert!(matches!(
            redirect_refusal(previous, &same, 0),
            Some(RedirectRefusal::TooMany(0))
        ));
    }

    #[test]
    fn only_https_or_loopback_http_urls_are_fetchable() {
        for url in [
            "https://releases.example.test/release.json",
            "http://127.0.0.1:8080/release.json",
            "http://[::1]:8080/release.json",
        ] {
            assert!(http_url(url, false).is_ok(), "{url} must be fetchable");
        }

        for url in [
            "",
            "not a url",
            "ftp://releases.example.test/release.json",
            "http://releases.example.test/release.json",
        ] {
            assert!(
                matches!(http_url(url, false), Err(UpdateError::InvalidUrl(ref refused)) if refused == url),
                "{url:?} must be refused"
            );
        }
    }

    #[tokio::test]
    async fn a_redirect_past_the_cap_is_refused() {
        let dir = TempDir::new("check-update-redirects-cap");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let (url, server) = serve_redirects(&key, 4, b"the release artifact".to_vec(), false).await;
        let cfg = UpdateConfig {
            max_redirects: 3,
            ..UpdateConfig::default()
        };

        let result = check_update_with(
            &url,
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &cfg,
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::TooManyRedirects(3))),
            "{result:?}"
        );
        assert!(!install.exists());
        server.abort();
    }

    #[tokio::test]
    async fn a_redirect_off_http_is_refused_even_when_it_is_within_the_cap() {
        let dir = TempDir::new("check-update-redirect-scheme");
        let install = dir.join("install");
        let key = SigningKey::from_bytes(&TEST_SEED);
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let base = format!("http://{}", listener.local_addr().expect("an address"));
        let app = Router::new().route(
            "/off-http",
            get(|| async { Redirect::temporary("ftp://example.test/release.json") }),
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let result = check_update_with(
            &format!("{base}/off-http"),
            None,
            Channel::Stable,
            "2.0.2",
            &install,
            &UpdateConfig::default(),
            ReinstallPolicy::default(),
            &key.verifying_key(),
        )
        .await;

        assert!(
            matches!(result, Err(UpdateError::RedirectScheme(ref scheme)) if scheme == "ftp"),
            "{result:?}"
        );
        assert!(!install.exists());
        server.abort();
    }

    #[test]
    fn a_plaintext_release_host_needs_the_opt_in_and_nothing_else_widens() {
        let strict = http_url("http://mirror.example.test/release.json", false)
            .expect_err("plain http is refused by default");
        assert!(matches!(strict, UpdateError::InvalidUrl(_)), "{strict:?}");
        let allowed = http_url("http://mirror.example.test/release.json", true)
            .expect("the operator named a tunnel");
        assert_eq!(allowed.scheme(), "http");

        assert!(http_url("http://user:pass@mirror.example.test/release.json", true).is_err());
        assert!(http_url("http://mirror.example.test/release.json?x=1", true).is_err());
        assert!(http_url("http://mirror.example.test/release.json#f", true).is_err());
        assert!(http_url("ftp://mirror.example.test/release.json", true).is_err());
        assert!(http_url("mirror.example.test/release.json", true).is_err());
    }
}
