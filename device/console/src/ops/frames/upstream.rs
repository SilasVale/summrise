//! How the console dials the device frame upstream: the configured feed settings, the
//! credential resolution (panel token or a signed frames-only grant) and the refusal
//! surface for a request that names its own upstream or credential. Extracted from
//! `frames.rs`; the feed loop lives in `upstream_loop`, and the registry and viewer
//! sockets stay in the frame module tree.

use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use ed25519_dalek::SigningKey;
use serde::Deserialize;
use serde_json::json;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::super::super::{unknown_device, ApiError, AppState, LinkRefusal, WS_DEVICE_DENIED};

#[derive(Clone, Debug, Default, Deserialize)]
pub(crate) struct FrameParams {
    pub(crate) target: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) codec: Option<String>,
    /// Never dialed. The upstream is a console setting, so this field exists only to refuse a
    /// request that names one instead of silently ignoring it.
    pub(crate) upstream: Option<String>,
}

/// Why an upstream feed could not be attached. Every case fails closed: no URL or no credential,
/// no frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FeedError {
    /// The console was started without a frame upstream.
    UpstreamRequired,
    /// The console was started without a frame credential.
    TokenRequired,
    /// The request named an upstream; the console accepts only its configured one.
    UpstreamNotAllowed,
    /// The request carried the device token; the console accepts only its configured one.
    ClientToken,
    /// The request carried a console grant; the console signs its own, per attempt.
    ClientGrant,
    /// Both a device token and a device id are configured. Startup refuses this; resolve is total.
    CredentialAmbiguous,
    /// The device refused the credential on the handshake (403).
    Refused,
    /// The console could not sign a grant (an unknown tool or an impossible lifetime).
    Signing,
    /// The configured upstream did not complete the WebSocket handshake.
    Handshake,
    /// A `mcp://` device at the panel door: the scheme belongs to the service door.
    WrongDoor,
    /// The configured device is neither a bare id nor `panel://<64-hex id>`.
    MalformedDevice,
}

impl FeedError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::UpstreamRequired => "upstream_required",
            Self::TokenRequired => "device_token_required",
            Self::UpstreamNotAllowed => "upstream_not_allowed",
            Self::ClientToken => "device_token_not_client_supplied",
            Self::ClientGrant => "console_grant_not_client_supplied",
            Self::CredentialAmbiguous => "frame_credential_ambiguous",
            Self::Refused => "device_refused_credential",
            Self::Signing => "console_grant_signing_failed",
            Self::Handshake => "upstream_unreachable",
            Self::WrongDoor => "wrong_door",
            Self::MalformedDevice => "invalid_service_uri",
        }
    }

    /// One sentence the handler returns with the code. It never repeats a URL or a credential.
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::UpstreamRequired => "the console has no frame upstream configured",
            Self::TokenRequired => "the console has no frame credential configured",
            Self::UpstreamNotAllowed => {
                "the upstream is a console setting; a request cannot name it"
            }
            Self::ClientToken => {
                "the device token is a console setting; a request cannot supply it"
            }
            Self::ClientGrant => {
                "the console grant is signed by the console; a request cannot supply it"
            }
            Self::CredentialAmbiguous => "the console has both a device token and a device id",
            Self::Refused => {
                "the device refused the console grant; is the console grant key pinned in that device build?"
            }
            Self::Signing => "the console could not sign a frame grant",
            Self::Handshake => "the configured upstream did not accept the handshake",
            Self::WrongDoor => {
                "mcp:// addresses an MCP service; pass panel:// or a device id"
            }
            Self::MalformedDevice => {
                "a panel address names one device id: 64 lowercase hex characters"
            }
        }
    }
}

/// The upstream handshake carries the device capability token as a header, never a URL query (a URL
/// is logged and cached). A request carrying this header is refused: the token is configured on the
/// console, and accepting one from the client would let a caller choose the credential.
pub(crate) const DEVICE_TOKEN_HEADER: &str = "x-summrise-ops-device-token";

/// The header a console grant travels in. It is the device's constant too, shared from
/// `summrise-core`, so the two ends of the signature cannot drift.
pub(crate) use summrise_core::grant::CONSOLE_GRANT_HEADER;

/// The one tool the frame route needs, as the registry names it.
const FRAME_TOOL: &str = "browser.cast";

/// How long one frame grant lives: long enough for the handshake that uses it, short enough that a
/// leaked envelope is stale almost immediately.
const GRANT_LIFETIME_S: u64 = 60;

/// What the console signs frame grants with: the operator's grant key and the console clock.
#[derive(Clone)]
pub(crate) struct GrantSigning {
    pub(crate) key: Arc<SigningKey>,
    pub(crate) now: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// The workspace's grant epoch at signing time, read per grant: a revocation between two
    /// handshakes must reach the next envelope.
    pub(crate) epoch: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl GrantSigning {
    /// The signing facts a frame subscription needs, read from the console state: the same
    /// construction the viewer socket makes at its own call site.
    pub(crate) fn from_app(app: &AppState) -> Self {
        let app = app.clone();
        Self {
            key: Arc::new(app.grant_key.clone()),
            now: app.now.clone(),
            epoch: Arc::new(move || app.workspace().grant_epoch),
        }
    }
}

/// One attempt's grant signer: a fresh, single-use envelope for every handshake.
#[derive(Clone)]
pub(crate) struct GrantSigner {
    device_id: String,
    signing: GrantSigning,
}

impl std::fmt::Debug for GrantSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The key never appears in a log line, a panic message or a gap detail.
        f.debug_struct("GrantSigner")
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

impl GrantSigner {
    pub(crate) fn new(device_id: String, signing: GrantSigning) -> Self {
        Self { device_id, signing }
    }

    /// Sign one envelope for the next handshake attempt.
    ///
    /// A reconnect signs again: the device keeps no state to refresh, and the nonce makes the
    /// previous envelope unusable after its one admission.
    pub(crate) fn fresh(&self) -> Result<crate::grants::GrantEnvelope, crate::grants::GrantError> {
        let signed = crate::grants::sign(
            &self.signing.key,
            &self.device_id,
            vec![FRAME_TOOL.to_owned()],
            GRANT_LIFETIME_S,
            false,
            (self.signing.now)(),
            (self.signing.epoch)(),
        )?;
        Ok(crate::grants::GrantEnvelope {
            grant: signed.grant,
            signature: crate::hex::encode(&signed.signature.to_bytes()),
        })
    }
}

/// The credential a frame feed presents on the device handshake.
#[derive(Clone, Debug)]
pub(crate) enum Credential {
    /// This boot's panel token, from the operator's private file (break-glass).
    PanelToken(String),
    /// A per-attempt, frames-only console grant.
    ConsoleGrant(GrantSigner),
}

/// One resolved feed: where to dial and what to present.
#[derive(Clone, Debug)]
pub(crate) struct FeedConfig {
    pub(crate) url: String,
    pub(crate) credential: Credential,
}

/// The frame feed as the console was started with. Every fact is server configuration: nothing in
/// a request can add to, replace or read them back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameFeedSettings {
    /// The one upstream this console may dial. `None` means it relays no frames at all.
    upstream: Option<String>,
    /// The device capability token sent on that handshake, from a private file (break-glass).
    token: Option<String>,
    /// The device a signed frame grant names, instead of the token.
    device: Option<String>,
}

impl FrameFeedSettings {
    pub(crate) fn new(
        upstream: Option<String>,
        token: Option<String>,
        device: Option<String>,
    ) -> Self {
        Self {
            upstream,
            token,
            device,
        }
    }

    /// The configured upstream, if the console was started with one.
    pub(crate) fn configured_upstream(&self) -> Option<&str> {
        self.upstream.as_deref().filter(|url| !url.is_empty())
    }

    /// The device the relay was started with, in either spelling (bare id or `panel://<id>`).
    pub(crate) fn configured_device(&self) -> Option<&str> {
        self.device.as_deref().filter(|device| !device.is_empty())
    }

    /// The CDP target named by the configured upstream's `target` query, if it names one.
    ///
    /// The console dials exactly one fixed URL, so this is the only target it can honestly show a
    /// viewport: what that URL names, never a target a viewer asked for. Parsing the configured
    /// value with the same URI type the handshake uses keeps the answer about the real destination.
    pub(crate) fn target(&self) -> Option<String> {
        let uri: axum::http::Uri = self.configured_upstream()?.parse().ok()?;
        uri.query()?.split('&').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            (key == "target" && !value.is_empty()).then(|| value.to_owned())
        })
    }

    /// This boot's panel token, when the console was started with one. The device target list is a
    /// loopback panel read, so a grant-only console has no credential for it.
    pub(super) fn panel_token(&self) -> Option<&str> {
        self.token.as_deref().filter(|token| !token.is_empty())
    }

    /// Whether `candidate` is the one upstream this console may dial.
    ///
    /// The allowlist is exactly the configured value, matched exactly: a different scheme, port,
    /// path or a trailing slash is a different destination, not "close enough". The URL must also
    /// still be a dialable WebSocket URL, so a configuration that slipped past startup dials
    /// nothing.
    pub(crate) fn allows(&self, candidate: &str) -> bool {
        self.upstream.as_deref() == Some(candidate)
            && (candidate.starts_with("ws://") || candidate.starts_with("wss://"))
            && candidate.into_client_request().is_ok()
    }

    /// Resolve the feed from configuration only. Every failure is closed: no URL or no credential
    /// means no frames, never a fallback to something the request named.
    pub(crate) fn resolve(&self, signing: &GrantSigning) -> Result<FeedConfig, FeedError> {
        let url = self
            .configured_upstream()
            .ok_or(FeedError::UpstreamRequired)?;
        if !self.allows(url) {
            return Err(FeedError::UpstreamNotAllowed);
        }
        let token = self.token.as_deref().filter(|token| !token.is_empty());
        // A URI is a door spelling, not a new wire fact: the grant always names the bare id.
        let device = match self.configured_device() {
            Some(value) => Some(crate::config::panel_device(value).map_err(
                |error| match error {
                    crate::config::PanelDeviceError::WrongDoor => FeedError::WrongDoor,
                    _ => FeedError::MalformedDevice,
                },
            )?),
            None => None,
        };
        let credential = match (token, device) {
            (Some(token), None) => Credential::PanelToken(token.to_owned()),
            (None, Some(device)) => {
                Credential::ConsoleGrant(GrantSigner::new(device.to_owned(), signing.clone()))
            }
            (None, None) => return Err(FeedError::TokenRequired),
            // Startup refuses both credentials; resolve stays total rather than silently choosing.
            (Some(_), Some(_)) => return Err(FeedError::CredentialAmbiguous),
        };
        Ok(FeedConfig {
            url: url.to_owned(),
            credential,
        })
    }
}

/// One request's feed decision. Neither an upstream nor a credential named by the client is used
/// as a source: both are refused, so the only URL ever dialed and the only credential ever sent are
/// the ones startup configured.
///
/// Before that decision, a configured device is resolved once at this door: a bare id and
/// `panel://<id>` name the same machine and take the one registry authz pass. A foreign workspace
/// gets the same 404 as no machine, and an offline machine keeps the door's existing 503. No audit
/// row is added and the panel's own route and loopback gate are unchanged.
pub(super) fn resolve_panel_target(app: &AppState) -> Result<Option<String>, ApiError> {
    let Some(configured) = app.ops_frames.settings().configured_device() else {
        return Ok(None);
    };
    let id = match crate::config::panel_device(configured) {
        Ok(id) => id,
        Err(error) => return Err(ApiError::bad_request(error.code()).saying(error.detail())),
    };
    match app.device_for(&app.principal(), id, WS_DEVICE_DENIED) {
        Ok(_) => {}
        Err(error) if error.status == StatusCode::NOT_FOUND => return Err(unknown_device(id)),
        Err(error) => return Err(error),
    }
    if !app.channels.online_for(&app.principal().workspace, id) {
        let now = (app.now)();
        return Err(LinkRefusal::from_state(app.link_state(id, now), now).into_api_error());
    }
    Ok(Some(id.to_owned()))
}

/// One request's feed decision. Neither an upstream nor a credential named by the client is used
/// as a source: both are refused, so the only URL ever dialed and the only credential ever sent are
/// the ones startup configured.
pub(crate) fn feed_for(
    settings: &FrameFeedSettings,
    params: &FrameParams,
    headers: &HeaderMap,
    signing: &GrantSigning,
) -> Result<FeedConfig, FeedError> {
    if params.upstream.is_some() {
        return Err(FeedError::UpstreamNotAllowed);
    }
    if headers.contains_key(DEVICE_TOKEN_HEADER) {
        return Err(FeedError::ClientToken);
    }
    if headers.contains_key(CONSOLE_GRANT_HEADER) {
        return Err(FeedError::ClientGrant);
    }
    settings.resolve(signing)
}

/// The 4xx answer for a feed that could not be attached. A missing or client-supplied credential is
/// a refusal (403); a missing or client-named upstream is a bad request (400).
pub(crate) fn feed_refusal(error: FeedError) -> axum::response::Response {
    let status = match error {
        FeedError::UpstreamRequired | FeedError::UpstreamNotAllowed => StatusCode::BAD_REQUEST,
        FeedError::WrongDoor | FeedError::MalformedDevice => StatusCode::BAD_REQUEST,
        _ => StatusCode::FORBIDDEN,
    };
    (
        status,
        Json(json!({ "error": error.code(), "detail": error.detail() })),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::tests::signing;

    fn configured_feed() -> FrameFeedSettings {
        FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            Some("server-token".to_owned()),
            None,
        )
    }

    fn configured_grant_feed() -> FrameFeedSettings {
        FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            None,
            Some("ab".repeat(32)),
        )
    }

    /// N4: a `panel://<id>` device in the relay's config resolves to the same grant as a bare id.
    /// The device never sees the URI: it is a door spelling, not a new wire fact.
    #[test]
    fn a_panel_uri_device_resolves_to_the_same_grant_as_a_bare_id() {
        let id = "ab".repeat(32);
        let bare = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some(id.clone()),
        )
        .resolve(&signing())
        .expect("a bare id resolves");
        let uri = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some(format!("panel://{id}")),
        )
        .resolve(&signing())
        .expect("a panel URI resolves");
        let (Credential::ConsoleGrant(bare_signer), Credential::ConsoleGrant(uri_signer)) =
            (&bare.credential, &uri.credential)
        else {
            panic!("both feeds sign a grant");
        };
        assert_eq!(bare_signer.device_id, id);
        assert_eq!(uri_signer.device_id, id);
        let bare_grant = bare_signer.fresh().unwrap().grant;
        let uri_grant = uri_signer.fresh().unwrap().grant;
        assert_eq!(uri_grant.device_id, bare_grant.device_id);
        assert_eq!(uri_grant.tools, bare_grant.tools);
    }

    /// The wrong door is refused before any dial or signing, in the ADR's exact bounded words.
    #[test]
    fn an_mcp_uri_at_the_panel_relay_is_refused_with_its_door() {
        let settings = FrameFeedSettings::new(
            configured_feed().configured_upstream().map(str::to_owned),
            None,
            Some("mcp://terminal".to_owned()),
        );
        let error = settings.resolve(&signing()).expect_err("the wrong door");
        assert_eq!(error, FeedError::WrongDoor);
        assert_eq!(
            error.detail(),
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
    }

    #[test]
    fn a_malformed_panel_device_is_a_typed_refusal() {
        for device in ["panel://", "panel://terminal", "http://x", "panel://ab"] {
            let settings = FrameFeedSettings::new(
                configured_feed().configured_upstream().map(str::to_owned),
                None,
                Some(device.to_owned()),
            );
            let error = settings.resolve(&signing()).expect_err(device);
            assert_eq!(error, FeedError::MalformedDevice, "{device}");
            assert!(!error.detail().contains(device), "no echo: {device}");
        }
    }

    #[test]
    fn ops_target_is_read_from_the_configured_upstream_only() {
        let settings = FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1&mode=live".to_owned()),
            Some("server-token".to_owned()),
            None,
        );
        assert_eq!(settings.target().as_deref(), Some("cdp-1"));
        // No query is no target; an empty value is not a target either.
        assert_eq!(configured_feed().target(), None);
        assert_eq!(
            FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames?target=".to_owned()),
                Some("server-token".to_owned()),
                None,
            )
            .target(),
            None
        );
        // Reading the target never widens the allowlist: the URL with its query is the one URL.
        assert!(settings.allows("ws://127.0.0.1:7738/ops/frames?target=cdp-1&mode=live"));
        assert!(!settings.allows("ws://127.0.0.1:7738/ops/frames"));
    }

    #[test]
    fn ops_client_supplied_upstream_is_refused_and_never_dialed() {
        let settings = configured_feed();
        // Both a foreign URL and a repeat of the configured one are refused: the client is never
        // the source of the upstream, even when it guesses right.
        for requested in [
            "ws://evil.example/ops/frames",
            "ws://127.0.0.1:7738/ops/frames",
            "ws://127.0.0.1:7738/ops/frames/",
        ] {
            let params = FrameParams {
                upstream: Some(requested.to_owned()),
                ..FrameParams::default()
            };
            assert_eq!(
                feed_for(&settings, &params, &HeaderMap::new(), &signing())
                    .expect_err("a client-named upstream"),
                FeedError::UpstreamNotAllowed,
                "requested={requested}"
            );
        }
    }

    #[test]
    fn ops_configured_upstream_is_the_only_one_used() {
        let settings = configured_feed();
        assert!(settings.allows("ws://127.0.0.1:7738/ops/frames"));
        // Exact match: another port, scheme or trailing slash is another destination.
        assert!(!settings.allows("ws://127.0.0.1:7739/ops/frames"));
        assert!(!settings.allows("http://127.0.0.1:7738/ops/frames"));
        assert!(!settings.allows("ws://127.0.0.1:7738/ops/frames/"));
        assert!(!settings.allows("wss://evil.example/ops/frames"));

        let feed = feed_for(
            &settings,
            &FrameParams::default(),
            &HeaderMap::new(),
            &signing(),
        )
        .expect("a configured feed");
        assert_eq!(feed.url, "ws://127.0.0.1:7738/ops/frames");
        assert!(matches!(
            feed.credential,
            Credential::PanelToken(token) if token == "server-token"
        ));
        // A console with no upstream (or no token) relays nothing; it never falls back.
        assert_eq!(
            feed_for(
                &FrameFeedSettings::default(),
                &FrameParams::default(),
                &HeaderMap::new(),
                &signing()
            )
            .expect_err("no upstream"),
            FeedError::UpstreamRequired
        );
        assert_eq!(
            FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
                None,
                None
            )
            .resolve(&signing())
            .expect_err("no credential"),
            FeedError::TokenRequired
        );
        // An upstream that is not dialable is not in the allowlist either.
        assert_eq!(
            FrameFeedSettings::new(Some("not-a-url".to_owned()), Some("t".to_owned()), None)
                .resolve(&signing())
                .expect_err("not dialable"),
            FeedError::UpstreamNotAllowed
        );
    }

    #[test]
    fn ops_device_token_is_never_taken_from_the_client() {
        let settings = configured_feed();
        let mut headers = HeaderMap::new();
        headers.insert(
            DEVICE_TOKEN_HEADER,
            "client-token".parse().expect("a valid header value"),
        );
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client token"),
            FeedError::ClientToken
        );
        // Repeating the configured value does not help: the header itself is refused.
        headers.insert(
            DEVICE_TOKEN_HEADER,
            "server-token".parse().expect("a valid header value"),
        );
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client token"),
            FeedError::ClientToken
        );
        // The resolved feed always carries the server's token, never a request value.
        assert!(matches!(
            settings.resolve(&signing()).expect("a configured feed").credential,
            Credential::PanelToken(token) if token == "server-token"
        ));
        assert_eq!(
            FeedError::ClientToken.code(),
            "device_token_not_client_supplied"
        );
        assert_eq!(FeedError::UpstreamNotAllowed.code(), "upstream_not_allowed");
    }

    #[test]
    fn ops_grant_mode_names_the_device_and_signs_a_frames_only_grant() {
        let settings = configured_grant_feed();
        let feed = feed_for(
            &settings,
            &FrameParams::default(),
            &HeaderMap::new(),
            &signing(),
        )
        .expect("a grant feed");
        assert_eq!(feed.url, "ws://127.0.0.1:7738/ops/frames");
        let Credential::ConsoleGrant(signer) = feed.credential else {
            panic!("a device id must resolve to a console grant");
        };

        let first = signer.fresh().expect("a frame grant");
        assert_eq!(first.grant.device_id, "ab".repeat(32));
        assert_eq!(first.grant.tools, vec!["browser.cast".to_owned()]);
        assert!(!first.grant.allow_destructive);
        assert_eq!(first.grant.expires_at_ms, 1_700_000_000_000 + 60_000);
        assert_eq!(first.grant.nonce.len(), 32);
        // The console's signature is exactly what the device verifies against its pinned key.
        summrise_core::grant::verify(
            &first.grant,
            &first.signature,
            &signing().key.verifying_key(),
        )
        .expect("the device's verification accepts the console's grant");

        let second = signer.fresh().expect("a second frame grant");
        assert_ne!(
            first.grant.nonce, second.grant.nonce,
            "a reconnect must sign a new grant, not replay the admitted one"
        );
    }

    #[test]
    fn ops_console_grant_is_never_taken_from_the_client() {
        let settings = configured_grant_feed();
        let mut headers = HeaderMap::new();
        headers.insert(CONSOLE_GRANT_HEADER, "{}".parse().expect("a header value"));
        assert_eq!(
            feed_for(&settings, &FrameParams::default(), &headers, &signing())
                .expect_err("a client grant"),
            FeedError::ClientGrant
        );
        assert_eq!(
            FeedError::ClientGrant.code(),
            "console_grant_not_client_supplied"
        );
    }

    #[test]
    fn ops_two_credentials_are_ambiguous_not_a_silent_choice() {
        let settings = FrameFeedSettings::new(
            Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            Some("server-token".to_owned()),
            Some("ab".repeat(32)),
        );
        assert_eq!(
            settings.resolve(&signing()).expect_err("two credentials"),
            FeedError::CredentialAmbiguous
        );
    }
}
