//! The browser entry's router leg: ask the control role for a signed route to the service.
//!
//! A child of [`super`]: `browser.rs` keeps the door (state, router, the call handler and the
//! request facts), and this module owns everything that asks the router - the request it makes,
//! the two refusals and the answer's meaning. On a hub entry the router is the opened control
//! role in-process (`serve::route_for_browser` over the mesh broker lookup); a node entry has
//! no control state and keeps only the directory's refusal spelling, never minting a route.

use std::sync::Arc;

use summrise_control::serve::{
    route_for_browser, store_role, BrowserRouteRefusal, BrowserRouteRequest, ControlState,
};
use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::{PrincipalCredential, ServiceName, SubkeyCertificate};

use crate::entry::directory::DirectoryStore;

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

/// The router leg this process can run: the opened control role on a hub entry (in-process
/// route issuance over the directory/registry/policy and the mesh broker lookup), else the
/// entry directory's refusal spelling.
///
/// A node entry has no control state; it never mints a route, and the directory alone only
/// decides whether the name is known (`Unavailable`) or not (`Unknown`).
pub(crate) fn route_source(
    control: Option<ControlState>,
    directory: Arc<DirectoryStore>,
) -> Arc<dyn RouteSource> {
    match control {
        Some(state) => Arc::new(ControlRoute { state }),
        None => Arc::new(DirectoryRoute { directory }),
    }
}

/// The control role as the router leg: in-process route issuance (`serve::route_for_browser`),
/// the same resolution/policy/revocation/broker rules the console's `/peer/resolve` ran.
///
/// The hub entry is the caller: the control role mints the route with the hub's own node id and
/// the current epoch subkey (never a root signature), over the mesh broker candidates. The
/// entry's existing route checks (signature, chain, target, credential) stay in `browser::call`.
pub(crate) struct ControlRoute {
    pub(crate) state: ControlState,
}

#[axum::async_trait]
impl RouteSource for ControlRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        let claims = &request.credential.assertion.assertion;
        let now_ms = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let issued = route_for_browser(
            &self.state,
            BrowserRouteRequest {
                workspace: &claims.workspace,
                role: store_role(claims.role),
                service: request.service,
                device: request.device,
                now_ms,
            },
        )
        .await;
        match issued {
            Ok(route) => Ok(BelievedRoute {
                grant: route.envelope().clone(),
                certificate: route.certificate().cloned(),
            }),
            // The console peer door's mapping: a policy/unresolved refusal is the bare
            // `unknown` (403); a broker/signing/source failure is the typed `unavailable` (503).
            Err(BrowserRouteRefusal::Unavailable) => Err(RouteRefusal::Unavailable),
            Err(_) => Err(RouteRefusal::Unknown),
        }
    }
}

/// The old console peer-door answer as a route: test-only now that the hub entry issues routes
/// in-process. Kept to exercise the route envelope/certificate parsing the call door still uses
/// for credentials it believes.
#[cfg(test)]
use serde_json::Value;

#[cfg(test)]
pub(crate) fn route_from_answer(
    status: u16,
    body: &Value,
    subkey: &crate::entry::subkey::SubkeyTrust,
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
            subkey
                .verify(&certificate, grant.route_grant.grant_epoch, now_ms)
                .map_err(|_| RouteRefusal::Unavailable)?;
            Some(certificate)
        }
    };
    Ok(BelievedRoute { grant, certificate })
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
