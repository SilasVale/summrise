//! The hub-entry URL rules and the one HTTP request this mode makes.

use reqwest::Url;

use super::types::{CONNECT_TIMEOUT, MAX_RESPONSE_BYTES, TOTAL_TIMEOUT};
use super::EnrollError;

/// Parse and validate the hub entry base URL this enrollment posts to.
///
/// This is the release path's transport rule plus the shape this route needs: `summrise_release`
/// owns "https unless loopback" (`http` is allowed only for `127.0.0.1`, `::1` and `localhost`), so
/// enrollment cannot post the one-time code and receive the enrollment credential in cleartext to
/// a remote host (review I1). A query or fragment is refused because the route appended below is
/// `/devices`; userinfo is refused because the base is persisted in `console.json` and printed.
pub(super) fn parse_hub_url(text: &str, allow_plaintext: bool) -> Result<Url, EnrollError> {
    let text = text.trim();
    let url = match summrise_release::parse_release_url(text) {
        Ok(url) => url,
        // `--allow-plaintext` widens the scheme, nothing else: an absolute http URL with a host,
        // no userinfo, query or fragment. Everything the strict rule checks about the shape still
        // applies, so the flag cannot smuggle in a redirect target or a credential.
        Err(_) if allow_plaintext => {
            let url = Url::parse(text).map_err(|_| EnrollError::BadUrl(text.to_owned()))?;
            if url.scheme() != "http" {
                return Err(EnrollError::BadUrl(text.to_owned()));
            }
            url
        }
        Err(_) => return Err(EnrollError::BadUrl(text.to_owned())),
    };
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(EnrollError::BadUrl(text.to_owned()));
    }
    Ok(url)
}

/// The registration route under a hub entry base that may carry a path prefix.
pub(super) fn devices_url(base: &Url) -> Url {
    let mut url = base.clone();
    let path = format!("{}/devices", url.path().trim_end_matches('/'));
    url.set_path(&path);
    url
}

/// POST the registration body and return the raw response.
pub(super) async fn request(url: &Url, body: &[u8]) -> Result<reqwest::Response, EnrollError> {
    let client = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        // A redirect is a status this mode reports, not a second host it follows: the body carries
        // a one-time code, and an honest hub entry has no reason to move the request elsewhere.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| EnrollError::Console {
            url: url.to_string(),
            detail: error.to_string(),
        })?;
    client
        .post(url.clone())
        .header("content-type", "application/json")
        .body(body.to_vec())
        .send()
        .await
        .map_err(|error| EnrollError::Console {
            url: url.to_string(),
            detail: error.to_string(),
        })
}

/// Read a response body, refusing one larger than the cap while it is being read.
pub(super) async fn read_body(
    mut response: reqwest::Response,
    url: &Url,
) -> Result<Vec<u8>, EnrollError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| EnrollError::Console {
            url: url.to_string(),
            detail: error.to_string(),
        })?
    {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(EnrollError::BadResponse {
                detail: format!("the body is larger than the {MAX_RESPONSE_BYTES}-byte cap"),
            });
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
