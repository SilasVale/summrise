//! The browser-pack fetcher is **retired**: the runtime has no third-party pack download.
//!
//! The managed Chromium pack is bundled by the release installer (`BROWSER_SOURCE` on Windows;
//! `scripts/install-browser-pack.sh` on Unix) and verified from `<install>/browser/current`.
//! This type remains as a refusing compatibility surface (the product path now calls
//! [`crate::update::verify_browser_pack_audited`]); it holds no HTTP client and every `fetch` call
//! refuses without touching the network.

use crate::update;

use super::UpdateConfig;

/// A refusing stand-in for the retired pack downloader. It has no network transport.
#[derive(Clone, Copy, Debug, Default)]
#[allow(dead_code)] // the retiring fetcher: refused everywhere, built nowhere on the product path
pub struct BrowserPackFetcher;

#[allow(dead_code)] // retained so old callers/tests can observe the refusal
impl BrowserPackFetcher {
    /// Compatibility constructor; no client is built and no network is reachable.
    pub fn new(_cfg: &UpdateConfig) -> Result<Self, super::UpdateError> {
        Ok(Self)
    }

    /// Refuse. The runtime never downloads the managed browser pack.
    pub async fn fetch(&self, pin: update::BrowserPackPin) -> Result<Vec<u8>, String> {
        Err(format!(
            "runtime browser-pack downloads are disabled; the release installer bundles {} at <install>/browser/current and the pack must be present and verified",
            pin.exe
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::BrowserPackFetcher;
    use crate::updater::UpdateConfig;

    /// The retired fetcher refuses immediately and names the installer as the source; it never
    /// builds a URL or contacts a host. The production start path no longer calls it at all.
    #[tokio::test]
    async fn the_browser_pack_fetcher_refuses_without_contacting_a_host() {
        let fetcher = BrowserPackFetcher::new(&UpdateConfig::default())
            .expect("the refusing fetcher constructs without a client");
        let error = fetcher
            .fetch(crate::update::BrowserPackPin::default())
            .await
            .expect_err("the runtime must never download the browser pack");
        assert!(
            error.contains("downloads are disabled") && error.contains("browser/current"),
            "the refusal names the installer source: {error}"
        );
    }
}
