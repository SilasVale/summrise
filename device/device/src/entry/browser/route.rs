//! The browser entry's router leg: ask the console for a signed route to the service.
//!
//! A child of [`super`]: `browser.rs` keeps the door (state, router, the call handler and the
//! request facts), and this module owns everything that asks the router - the request it makes,
//! the two refusals, the HTTP client, the console origin and the answer's meaning.

use std::sync::Arc;

use serde_json::{json, Value};

use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::{PrincipalCredential, ServiceName, SubkeyCertificate};

use crate::entry::directory::DirectoryStore;
use crate::entry::subkey::SubkeyTrust;

/// What the entry asks the router: the service, the workspace the assertion claims, and the
/// credential the router verifies for itself before it issues a route.
pub(crate) struct RouteRequest<'a> {
    /// The page's portable credential, forwarded as it arrived.
    // The production router leg sends only the service to the console; a test route source
    // reads these to prove what the entry asked with.
    #[allow(dead_code)]
    pub credential: &'a PrincipalCredential,
    /// The service the call names (the one `ServiceName` rule, no second schema).
    #[allow(dead_code)]
    pub service: &'a ServiceName,
    /// The assertion's signed workspace claim; the router decides whether it admits it.
    #[allow(dead_code)]
    pub workspace: &'a str,
    /// The device the caller already named: the target rows (`/mcp`, `/mcp/:id`) and the S3
    /// terminal path give `Some`, a service-only call (`/entry/mcp`) gives `None`. When it is
    /// `Some`, the answer must be for exactly that device - another holder's route is never an
    /// answer to this ask. The id is a 64-lowercase-hex peer/node id, the space the signed
    /// route's target lives in.
    pub device: Option<&'a str>,
}

/// Why no route was issued. Closed, fieldless, and no variant carries a device id or a label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteRefusal {
    /// The router resolved no admitted device for this service.
    Unknown,
    /// The router could not be asked (not configured, offline, or not answering).
    Unavailable,
}

impl RouteRefusal {
    /// The bare wire code a page sees. It names nothing the page did not send.
    pub(crate) fn code(self) -> &'static str {
        match self {
            RouteRefusal::Unknown => "unknown",
            RouteRefusal::Unavailable => "unavailable",
        }
    }
}

/// The router leg: ask the console for a signed route to the service.
///
/// The production answer comes from the console's router (`issue_route`); tests inject one so the
/// entry's own behavior is provable without a live control plane.
#[axum::async_trait]
pub(crate) trait RouteSource: Send + Sync {
    /// Ask for one route. The credential is the page's, unmodified.
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal>;
}

/// One route answer the entry believes: the signed grant and, when the issuer signed with an
/// epoch subkey, the certificate that chained the signer to the pinned root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BelievedRoute {
    /// The signed route grant.
    pub grant: RouteGrantEnvelope,
    /// The certificate that chained the signer to the pinned root; `None` when the grant is
    /// root-signed. Only the certificate is stored - never a derived key - so every consumer
    /// derives the verifying key from it against the one trust
    /// (`SubkeyTrust::assertion_key`) and there is no key/certificate pair to desync.
    pub certificate: Option<SubkeyCertificate>,
}

/// The router leg this process can run: the console's peer door when the console URL and this
/// node's token are both configured, else the entry directory.
///
/// The token file is the console channel's own registration response, read by the channel's
/// loader so there is one parser and one private-file rule. A process without a console link has
/// nothing to ask the console and falls back to its own directory's refusal spelling.
pub(crate) fn route_source(
    config: &crate::config::Config,
    directory: Arc<DirectoryStore>,
    subkey: SubkeyTrust,
) -> Arc<dyn RouteSource> {
    let endpoint = crate::console::ConsoleEndpoint::from_config(config)
        .ok()
        .flatten();
    match (
        config.console_url.as_deref().and_then(http_origin),
        endpoint,
    ) {
        (Some(origin), Some(endpoint)) => Arc::new(ConsoleRoute {
            origin,
            token: endpoint.token,
            client: route_client(),
            subkey,
        }),
        _ => Arc::new(DirectoryRoute { directory }),
    }
}

/// The HTTP client one router call uses: bounded, and a redirect is a refusal, never a second
/// host this node's token is sent to.
fn route_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// The console's peer door as the router leg: one bounded POST for a signed route.
pub(crate) struct ConsoleRoute {
    /// The console's HTTP origin, no trailing slash (`http_origin`).
    pub(crate) origin: String,
    /// This node's console token, the same credential its channel authenticates with.
    pub(crate) token: String,
    pub(crate) client: reqwest::Client,
    /// The root pin and epoch floor a subkey certificate in the answer is checked against.
    pub(crate) subkey: SubkeyTrust,
}

#[axum::async_trait]
impl RouteSource for ConsoleRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        // Only what the router needs: the service, plus the device when the caller already
        // named one (its id rides beside the service; with no device named the body is exactly
        // the service-only ask). The browser's credential and workspace stay at the entry - the
        // console authenticates this node by its own token, and the entry already refused a
        // foreign workspace before asking.
        let mut body = json!({ "service": request.service.as_str() });
        if let Some(device) = request.device {
            body["device"] = json!(device);
        }
        let answer = self
            .client
            .post(format!("{}/peer/resolve", self.origin))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let status = answer.status().as_u16();
        let bytes = answer
            .bytes()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| RouteRefusal::Unavailable)?;
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        route_from_answer(status, &body, &self.subkey, now)
    }
}

/// The console's answer as a route.
///
/// A signed v1 envelope is consumed; a policy refusal is the bare `unknown` the door already
/// answered; anything else - the flag off, no broker view, an unreadable or absent route - is the
/// typed `unavailable`. No variant names a device or a workspace.
///
/// A certificate beside the route is verified before the route is believed: the root pin, the
/// epoch floor and the grant's own epoch decide, and a chain that does not verify is the same
/// typed `unavailable` - a subkey is never believed on its own say-so. An answer with no
/// certificate is the root-signed path, unchanged.
pub(crate) fn route_from_answer(
    status: u16,
    body: &Value,
    subkey: &SubkeyTrust,
    now_ms: u64,
) -> Result<BelievedRoute, RouteRefusal> {
    if status == 403 {
        return Err(RouteRefusal::Unknown);
    }
    if status != 200 {
        return Err(RouteRefusal::Unavailable);
    }
    let route = body.get("route").ok_or(RouteRefusal::Unavailable)?;
    let grant = RouteGrantEnvelope::from_value(route).map_err(|_| RouteRefusal::Unavailable)?;
    let certificate = match body.get("subkey") {
        None => None,
        Some(value) => {
            let certificate =
                SubkeyCertificate::from_value(value).map_err(|_| RouteRefusal::Unavailable)?;
            // The early chain-check stays exactly as it was - a chain that does not verify is
            // `unavailable`, before the route is believed - but the verified certificate is
            // kept, not the derived key: consumers re-derive from it (§1.1 of the step-3 plan).
            subkey
                .verify(&certificate, grant.route_grant.grant_epoch, now_ms)
                .map_err(|_| RouteRefusal::Unavailable)?;
            Some(certificate)
        }
    };
    Ok(BelievedRoute { grant, certificate })
}

/// The console's HTTP origin from the channel URL: `ws` is `http`, `wss` is `https`, no trailing
/// slash. `None` for a value that is not a console URL (the channel loader refuses it too).
pub(crate) fn http_origin(console_url: &str) -> Option<String> {
    let base = console_url.trim().trim_end_matches('/');
    let (scheme, rest) = base.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        _ => return None,
    };
    if rest.is_empty() || rest.contains(char::is_whitespace) {
        return None;
    }
    Some(format!("{scheme}://{rest}"))
}

/// The router leg when this process cannot ask the console.
///
/// The entry directory decides only the refusal spelling: no known offerer in this
/// workspace - for a named device, no offer from that device itself - is the closed
/// `Unknown` (the same answer the console router gives an unresolved name), and a known
/// offerer is `Unavailable` - the entry cannot mint a
/// signed route (the signing key never travels to it), so a directory fact alone
/// never dials. A plaintext broker lookup is not a routing fact either.
pub(crate) struct DirectoryRoute {
    pub(crate) directory: Arc<DirectoryStore>,
}

#[axum::async_trait]
impl RouteSource for DirectoryRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        // The epoch floor is 1: staleness against the caller's pin is enforced where
        // the pin lives (the signed grant's epoch floor and the assertion verify),
        // not by a router leg that holds no pin fact. The directory's own resolve
        // still drops every foreign-workspace entry before this spelling is chosen.
        let answer = self
            .directory
            .query(request.workspace, request.service.clone(), 1);
        // A named device is known only when the named device itself offers the service: another
        // device's offer does not count as knowing it (and never becomes its route).
        let known = match request.device {
            Some(device) => answer
                .candidates
                .iter()
                .any(|candidate| candidate.node_id == device),
            None => !answer.candidates.is_empty(),
        };
        if known {
            Err(RouteRefusal::Unavailable)
        } else {
            Err(RouteRefusal::Unknown)
        }
    }
}
