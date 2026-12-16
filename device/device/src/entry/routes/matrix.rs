//! The entry door's route matrix: every method+path pair it can answer, and each row's class.
//!
//! A child of [`super`]: the classifier in `routes.rs` reads this one table and makes no second
//! copy. The order is documentary; matching prefers the most specific row.

use axum::http::Method;

/// What the entry does with a classified route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteClass {
    /// The entry serves it itself: the secret-free page, its assets, the identity document and the
    /// entry-local probes.
    Local,
    /// The control-plane class: the C3-4 rows are relayed by the proxy to the control
    /// plane's door; later-slice rows still answer 501. The relay target is the control
    /// plane behind the `ControlPlane` seam — over the console channel in the M3a
    /// transition, over the mesh to the control device's control door once the console
    /// handlers retire (C5b M3b); the classification here does not change with the
    /// transport, and neither does the wire.
    Control,
    /// A device-addressed class: dialed over the mesh in a later slice. 501 today.
    Target,
    /// The one pre-assertion bootstrap row (`POST /devices`): mounted by the hub entry outside
    /// the assertion gate, never behind the operator's verified principal.
    Enroll,
    /// Never relayed, from any client, with any credential. 403 today and always.
    Refused,
}

/// Which v1 slice makes a route work: the matrix's plan column, not a runtime decision.
///
/// It exists so the matrix can be reviewed as a whole ("every route has an owner, none is a
/// placeholder") without a second document drifting from the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Slice {
    /// The TLS door, the static page and the identity document (C3-1).
    C3_1,
    /// The matrix itself: the entry-local probes (C3-2).
    C3_2,
    /// Browser authentication at the entry (C3-3).
    C3_3,
    /// The control-plane class over the control door (C3-4; the door's transport is the
    /// `ControlPlane` seam's choice, console channel today, mesh control door at C5b M3b).
    C3_4,
    /// Target-addressed MCP routing over the mesh (C3-5).
    C3_5,
    /// Same-origin streaming, SSE and the ops WebSocket (C3-6).
    C3_6,
    /// No slice ever carries it: the route is refused by design.
    Never,
}

/// A route's stable name. It is what an error body carries - never the raw request path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RouteId(&'static str);

impl RouteId {
    /// The entry-local health probe, named by the code that mounts it.
    pub(crate) const HEALTH: RouteId = RouteId::new("health");
    /// The entry-local session probe, named by the code that mounts it.
    pub(crate) const SESSION: RouteId = RouteId::new("session");

    /// Build an id from a static name (const so the matrix can be a `const`).
    const fn new(id: &'static str) -> RouteId {
        RouteId(id)
    }

    /// The id as it appears in an error body.
    pub(crate) fn as_str(self) -> &'static str {
        self.0
    }
}

/// One row of the matrix: a method+path pair, its class, and the slice that carries it.
pub(crate) struct Route {
    /// The stable name carried by an error answer.
    pub(crate) id: RouteId,
    /// The HTTP method; a path is not a route without it.
    pub(crate) method: Method,
    /// The path pattern: literal segments, `:name` for exactly one segment.
    pub(crate) path: &'static str,
    /// The closed disposition.
    pub(crate) class: RouteClass,
    /// The v1 slice that makes it work. The door reads it (via [`classify`]) to tell the C3-4
    /// control rows it relays now from the later slices it still answers 501.
    pub(crate) slice: Slice,
}

/// One matrix row, written compactly so the table reads as a table.
macro_rules! route {
    ($id:literal, $method:ident, $path:literal, $class:ident, $slice:ident) => {
        Route {
            id: RouteId::new($id),
            method: Method::$method,
            path: $path,
            class: RouteClass::$class,
            slice: Slice::$slice,
        }
    };
}

/// Every method+path pair the entry door can answer, in inventory order (1-55) plus the one
/// entry-local addition (`/entry/identity`).
///
/// The order is documentary. Matching prefers the most specific row (fewest `:name` segments), so
/// `/mcp/all` is the aggregate route even beside `/mcp/:id`.
pub(crate) const MATRIX: &[Route] = &[
    // 1-8: bootstrap, enrollment and the one device channel that is never a browser's.
    route!("health", GET, "/health", Local, C3_2),
    route!("auth.login", POST, "/auth", Control, C3_3),
    route!("auth.next", GET, "/next", Control, C3_3),
    route!("session", GET, "/session", Local, C3_2),
    route!("auth.logout", POST, "/logout", Control, C3_3),
    route!("enroll.create", POST, "/enroll", Control, C3_4),
    route!("enroll.status", GET, "/enroll/status", Control, C3_4),
    route!("devices.register", POST, "/devices", Enroll, C3_4),
    route!(
        "devices.channel",
        GET,
        "/devices/:id/channel",
        Refused,
        Never
    ),
    // 9-26: the control-plane surface a browser may one day read.
    route!("mesh.status", GET, "/mesh", Control, C3_4),
    route!("fleet.mesh", GET, "/fleet/:id/mesh", Control, C3_4),
    route!("fleet.list", GET, "/fleet", Control, C3_4),
    route!("fleet.rename", POST, "/fleet/:id/name", Control, C3_4),
    route!(
        "fleet.connections.list",
        GET,
        "/fleet/:id/connections",
        Control,
        C3_4
    ),
    route!(
        "fleet.connections.save",
        POST,
        "/fleet/:id/connections",
        Control,
        C3_4
    ),
    route!(
        "fleet.connections.remove",
        DELETE,
        "/fleet/:id/connections/:connection",
        Control,
        C3_4
    ),
    route!("fleet.tools", GET, "/fleet/:id/tools", Control, C3_4),
    route!("fleet.remove", DELETE, "/fleet/:id", Control, C3_4),
    route!("tools.list", GET, "/tools", Control, C3_4),
    route!("grants.create", POST, "/grants", Control, C3_4),
    route!("tokens.list", GET, "/tokens", Control, C3_4),
    route!("tokens.create", POST, "/tokens", Control, C3_4),
    route!("tokens.revoke", DELETE, "/tokens/:id", Control, C3_4),
    route!("tokens.rotate", POST, "/tokens/:id/rotate", Control, C3_4),
    route!("workspace.read", GET, "/workspace", Control, C3_4),
    route!("workspace.policy", POST, "/workspace/policy", Control, C3_4),
    route!("workspace.grants", POST, "/workspace/grants", Control, C3_4),
    route!(
        "workspace.grant.revoke",
        POST,
        "/workspace/grants/revoke",
        Control,
        C3_4
    ),
    route!(
        "workspace.services",
        POST,
        "/workspace/services",
        Control,
        C3_4
    ),
    route!(
        "workspace.services.revoke",
        POST,
        "/workspace/services/revoke",
        Control,
        C3_4
    ),
    route!("workspace.shares", POST, "/workspace/shares", Control, C3_4),
    route!(
        "workspace.shares.revoke",
        POST,
        "/workspace/shares/revoke",
        Control,
        C3_4
    ),
    route!("workspace.mesh.read", GET, "/workspace/mesh", Control, C3_4),
    route!("workspace.mesh.set", POST, "/workspace/mesh", Control, C3_4),
    route!(
        "workspace.mesh.clear",
        DELETE,
        "/workspace/mesh",
        Control,
        C3_4
    ),
    route!("members.list", GET, "/members", Control, C3_4),
    route!(
        "members.join_codes",
        POST,
        "/members/join-codes",
        Control,
        C3_4
    ),
    route!("members.role", POST, "/members/:id/role", Control, C3_4),
    route!("members.remove", POST, "/members/:id/remove", Control, C3_4),
    route!(
        "assertion.mint",
        POST,
        "/principal/assertion",
        Control,
        C3_4
    ),
    // 27-29: MCP. Two routes name a device (target class), one aggregates at the control plane.
    route!("mcp.proxy", POST, "/mcp", Target, C3_5),
    route!("mcp.aggregate", POST, "/mcp/all", Control, C3_4),
    route!("mcp.device", POST, "/mcp/:id", Target, C3_5),
    // 30-50: reads, streams and the ops family.
    route!(
        "terminal.stream",
        GET,
        "/terminal/:device/:session/stream",
        Target,
        C3_6
    ),
    route!("audit.list", GET, "/audit", Control, C3_4),
    route!("installer.facts", GET, "/installer", Control, C3_4),
    route!(
        "installer.download",
        GET,
        "/installer/download",
        Control,
        C3_4
    ),
    route!("audit.export", GET, "/audit/export", Control, C3_4),
    route!("audit.source", GET, "/audit/source", Control, C3_4),
    route!("audit.day", GET, "/audit/day", Control, C3_4),
    route!("audit.join", GET, "/audit/join", Control, C3_4),
    route!("journal.read", GET, "/journal/read", Control, C3_4),
    route!("journal.day", GET, "/journal/day", Control, C3_4),
    route!(
        "activity.shot",
        GET,
        "/activity/shot/:device/:id",
        Target,
        C3_6
    ),
    // /denials is retired (S4b): no matrix row; the route answers the unknown-route 404 and no
    // store is read. The hub audit index is the one audit store the remaining J rows read.
    route!("ops.query", GET, "/ops/query", Control, C3_4),
    route!("ops.events", GET, "/ops/events", Control, C3_4),
    route!("ops.capability", POST, "/ops/capability", Control, C3_4),
    route!("ops.heartbeat", POST, "/ops/heartbeat", Control, C3_4),
    route!("ops.frames", GET, "/ops/frames", Target, C3_6),
    route!("ops.replay", GET, "/ops/replay", Control, C3_4),
    route!("ops.frames.pack", GET, "/ops/frames/pack", Control, C3_4),
    route!("ops.health", GET, "/ops/health", Control, C3_4),
    route!("ops.takeover", POST, "/ops/takeover", Control, C3_4),
    // 51-55: the page role and its one private stream.
    route!("page.root", GET, "/", Local, C3_1),
    route!("page.favicon", GET, "/favicon.ico", Local, C3_1),
    route!("page.icon", GET, "/assets/icon.png", Local, C3_1),
    route!("page.app", GET, "/app", Local, C3_1),
    route!("events.stream", GET, "/events", Control, C3_6),
    // The entry-local addition (not in the console inventory): the signed identity document.
    route!("entry.identity", GET, "/entry/identity", Local, C3_1),
];
