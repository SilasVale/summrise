//! The bounded HTTP fetcher for the pinned browser pack.

use reqwest::{Client, Url};

use crate::update;

use super::http::{build_pack_client, get_body};
use super::{UpdateConfig, UpdateError};

/// The one bounded HTTP fetcher for the pinned browser pack.
///
/// Staging and the post-swap re-check share this type, so both use the same timeouts and the same
/// cap while the body is read. It is only built when `deliver_browser_pack` is enabled: explicit-key
/// and mock update paths never reach the pack host.
#[derive(Clone)]
pub struct BrowserPackFetcher {
    client: Client,
}

impl BrowserPackFetcher {
    /// Build a fetcher from the update's transport bounds.
    pub fn new(cfg: &UpdateConfig) -> Result<Self, UpdateError> {
        Ok(Self {
            client: build_pack_client(cfg)?,
        })
    }

    /// A test-only seam: no request is made until [`Self::fetch`] is called.
    #[cfg(test)]
    pub(crate) fn from_client(client: Client) -> Self {
        Self { client }
    }

    /// Download the pinned zip, bounded by its pinned size.
    pub async fn fetch(&self, pin: update::BrowserPackPin) -> Result<Vec<u8>, String> {
        let url =
            Url::parse(&pin.url).map_err(|error| format!("invalid pinned pack URL: {error}"))?;
        get_body(
            &self.client,
            &url,
            pin.zip_bytes,
            UpdateError::BrowserPackTooLarge,
        )
        .await
        .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use crate::update;

    use super::BrowserPackFetcher;

    /// The pinned pack's registry redirects to a CDN host; the digest gate makes that safe.
    #[tokio::test]
    async fn browser_pack_fetcher_refuses_an_invalid_pinned_url() {
        let fetcher = BrowserPackFetcher::from_client(reqwest::Client::new());
        let pin = update::BrowserPackPin {
            url: "not a url".to_owned(),
            ..Default::default()
        };
        let error = fetcher
            .fetch(pin)
            .await
            .expect_err("an invalid pinned URL must be refused");
        assert!(error.contains("invalid pinned pack URL"), "{error}");
    }
}
