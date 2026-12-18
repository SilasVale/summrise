//! The hub entry's in-process control surface: the state the router reads, the verified
//! principal extension, the closed wire error, the route table, the router, the health facts
//! and the handlers moved from the console.
//!
//! The hub entry mounts [`router`] behind its operator-assertion gate + CSRF/origin rule +
//! ingress row, and [`crate::preauth::router`] outside that gate for `POST /devices`. Nothing
//! in this module opens a socket or installs a layer; the one network leg a control call may
//! make is the mesh broker candidate lookup behind the [`state::RouteBroker`] seam.

pub mod error;
pub mod handlers;
pub mod health;
pub mod router;
pub mod routes;
pub mod state;
pub mod wire;

pub use error::ApiError;
pub use handlers::peer::{
    route_for_browser, route_for_principal, route_for_target, BrowserRoute, BrowserRouteRefusal,
    BrowserRouteRequest, RouteIssueRefusal,
};
pub use health::{health_facts, HealthFacts, HealthFeatures};
pub use router::router;
pub use routes::{control_paths, route_by_id, ControlAuth, ControlRoute, CONTROL_ROUTES};
pub use state::{
    store_role, BrokerHealth, CachedRouteBroker, Clock, ControlCaller, ControlState, DayView,
    DeviceMeshView, FleetDay, MeshReadiness, MeshRouteBroker, NoFleetDay, NoMeshReadiness,
    NoPresence, NoRouteBroker, Presence, PresenceFacts, RetryFacts, RouteBroker, RouteBrokerError,
    SelfPresence, SystemClock, VerifiedPrincipal, ROUTE_CANDIDATE_FRESH_MS,
    ROUTE_CANDIDATE_STALE_MS,
};
