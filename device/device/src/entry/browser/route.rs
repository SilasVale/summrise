//! The browser entry's router leg: ask the console for a signed route to the service.
//!
//! A child of [`super`]: `browser.rs` keeps the door (state, router, the call handler and the
//! request facts), and this module owns everything that asks the router - the request it makes,
//! the two refusals, the HTTP client, the console origin and the answer's meaning.

use std::sync::Arc;

use serde_json::{json, Value};

use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::{PrincipalCredential, ServiceName};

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
    async fn route(&self, request: RouteRequest<'_>) -> Result<RouteGrantEnvelope, RouteRefusal>;
}

/// The router leg this process can run: the console's peer door when the console URL and this
/// node's token are both configured, else the typed `Unavailable`.
///
/// The token file is the console channel's own registration response, read by the channel's
/// loader so there is one parser and one private-file rule. A process without a console link has
/// nothing to ask, and says so instead of inventing a route.
pub(crate) fn route_source(config: &crate::config::Config) -> Arc<dyn RouteSource> {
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
        }),
        _ => Arc::new(UnavailableRoute),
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
}

#[axum::async_trait]
impl RouteSource for ConsoleRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<RouteGrantEnvelope, RouteRefusal> {
        // Only what the router needs: the service. The browser's credential and workspace stay at
        // the entry - the console authenticates this node by its own token, and the entry already
        // refused a foreign workspace before asking.
        let answer = self
            .client
            .post(format!("{}/peer/resolve", self.origin))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
            .body(json!({ "service": request.service.as_str() }).to_string())
            .send()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let status = answer.status().as_u16();
        let bytes = answer
            .bytes()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| RouteRefusal::Unavailable)?;
        route_from_answer(status, &body)
    }
}

/// The console's answer as a route.
///
/// A signed v1 envelope is consumed; a policy refusal is the bare `unknown` the door already
/// answered; anything else - the flag off, no broker view, an unreadable or absent route - is the
/// typed `unavailable`. No variant names a device or a workspace.
pub(crate) fn route_from_answer(
    status: u16,
    body: &Value,
) -> Result<RouteGrantEnvelope, RouteRefusal> {
    if status == 403 {
        return Err(RouteRefusal::Unknown);
    }
    if status != 200 {
        return Err(RouteRefusal::Unavailable);
    }
    let route = body.get("route").ok_or(RouteRefusal::Unavailable)?;
    RouteGrantEnvelope::from_value(route).map_err(|_| RouteRefusal::Unavailable)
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

/// The router leg when this process cannot ask one.
///
/// A typed `Unavailable` is the only honest answer: the entry cannot mint a route (the signing
/// key is the console's and never travels), and a plaintext broker lookup is not a routing fact.
struct UnavailableRoute;

#[axum::async_trait]
impl RouteSource for UnavailableRoute {
    async fn route(&self, _request: RouteRequest<'_>) -> Result<RouteGrantEnvelope, RouteRefusal> {
        Err(RouteRefusal::Unavailable)
    }
}
