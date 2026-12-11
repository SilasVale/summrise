//! The entry door's route matrix and demultiplexer.
//!
//! One table owns every method+path pair the public door can answer, and each row carries a closed
//! disposition: [`RouteClass::Local`] is served by the entry itself, [`RouteClass::Control`] and
//! [`RouteClass::Target`] are relayed in later slices (a closed 501 until then), and
//! [`RouteClass::Refused`] is never relayed from any client.
//!
//! The matrix is the whole surface: a path that is not a row is a 404, never a fall-through to a
//! device-local handler. The strict path rule in [`validate_path`] runs before matching, so the
//! entry's classifier and the eventual upstream parser cannot disagree about what a path means.

use axum::http::Method;

/// What the entry does with a classified route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteClass {
    /// The entry serves it itself: the secret-free page, its assets, the identity document and the
    /// entry-local probes.
    Local,
    /// The control-plane class: the C3-4 rows are relayed over the device channel by the proxy;
    /// later-slice rows still answer 501.
    Control,
    /// A device-addressed class: dialed over the mesh in a later slice. 501 today.
    Target,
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
    /// The control-plane class over the device channel (C3-4).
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
    route!("devices.register", POST, "/devices", Control, C3_4),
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
    route!("denials.list", GET, "/denials", Control, C3_4),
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

/// A row that matched a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Classified {
    /// The stable name of the matched row.
    pub(crate) id: RouteId,
    /// Its closed disposition.
    pub(crate) class: RouteClass,
    /// The v1 slice that makes the row work, read off the same matrix row (never a second table).
    pub(crate) slice: Slice,
}

/// Why a request produced no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteError {
    /// The path breaks the strict path rule; it is refused before any matching.
    PathInvalid,
    /// The path is well-formed but no matrix row names it (with this method).
    Unknown,
}

/// The strict path rule, applied before classification.
///
/// It is deliberately stricter than any upstream router: any percent-encoding at all, a doubled
/// slash, a `.` or `..` segment, a trailing slash (except the root), a backslash, NUL or a
/// non-ASCII byte is refused. The entry never needs an encoded path (ids are hex, the page paths
/// are literals), and refusing every encoding means no parser differential can exist between the
/// entry's classifier and the eventual handler.
pub(crate) fn validate_path(path: &str) -> Result<(), RouteError> {
    if !path.starts_with('/') || !path.is_ascii() {
        return Err(RouteError::PathInvalid);
    }
    if path.contains('\0') || path.contains('\\') || path.contains('%') || path.contains("//") {
        return Err(RouteError::PathInvalid);
    }
    if path.len() > 1 && path.ends_with('/') {
        return Err(RouteError::PathInvalid);
    }
    if path[1..]
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(RouteError::PathInvalid);
    }
    Ok(())
}

/// Classify one method+path pair against the matrix.
///
/// Path validity comes first (400), then the row lookup (404). A row is returned with its class,
/// never with a decision: the entry does not decide whether the eventual handler allows the call.
///
/// The most specific row wins: a literal segment beats a `:name` one, so `/mcp/all` is the
/// aggregate route even beside `/mcp/:id`. Two rows with equal specificity would be an ambiguous
/// matrix; that is answered as unknown rather than guessed.
pub(crate) fn classify(method: &Method, path: &str) -> Result<Classified, RouteError> {
    validate_path(path)?;
    let request_segments = segments(path);
    let mut best: Option<(&Route, usize)> = None;
    for route in MATRIX {
        if route.method.as_str() != method.as_str() {
            continue;
        }
        let pattern = segments(route.path);
        if pattern.len() != request_segments.len() {
            continue;
        }
        let mut params = 0usize;
        let mut matches = true;
        for (expected, actual) in pattern.iter().zip(request_segments.iter()) {
            if expected.starts_with(':') {
                params += 1;
            } else if expected != actual {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        if let Some((best_route, best_params)) = best {
            if params > best_params {
                continue;
            }
            if params == best_params && best_route.id != route.id {
                return Err(RouteError::Unknown);
            }
        }
        best = Some((route, params));
    }
    best.map(|(route, _)| Classified {
        id: route.id,
        class: route.class,
        slice: route.slice,
    })
    .ok_or(RouteError::Unknown)
}

/// The segments of a path: `/fleet/x` is `["fleet", "x"]`, `/` is empty.
fn segments(path: &str) -> Vec<&str> {
    if path == "/" {
        Vec::new()
    } else {
        path[1..].split('/').collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 55 method+path pairs of `r48-route-inventory.md:26-87`, copied by hand.
    ///
    /// The second copy is the point: the matrix and the inventory are written independently, so a
    /// row lost or invented in either shows up as a mismatch.
    const INVENTORY: &[(&str, &str)] = &[
        ("GET", "/health"),
        ("POST", "/auth"),
        ("GET", "/next"),
        ("GET", "/session"),
        ("POST", "/logout"),
        ("POST", "/enroll"),
        ("POST", "/devices"),
        ("GET", "/devices/:id/channel"),
        ("GET", "/mesh"),
        ("GET", "/fleet/:id/mesh"),
        ("GET", "/fleet"),
        ("POST", "/fleet/:id/name"),
        ("GET", "/fleet/:id/connections"),
        ("POST", "/fleet/:id/connections"),
        ("DELETE", "/fleet/:id/connections/:connection"),
        ("GET", "/fleet/:id/tools"),
        ("DELETE", "/fleet/:id"),
        ("GET", "/tools"),
        ("POST", "/grants"),
        ("GET", "/tokens"),
        ("POST", "/tokens"),
        ("DELETE", "/tokens/:id"),
        ("POST", "/tokens/:id/rotate"),
        ("GET", "/workspace"),
        ("POST", "/workspace/policy"),
        ("POST", "/workspace/grants"),
        ("POST", "/mcp"),
        ("POST", "/mcp/all"),
        ("POST", "/mcp/:id"),
        ("GET", "/terminal/:device/:session/stream"),
        ("GET", "/audit"),
        ("GET", "/installer"),
        ("GET", "/installer/download"),
        ("GET", "/audit/export"),
        ("GET", "/audit/source"),
        ("GET", "/audit/day"),
        ("GET", "/audit/join"),
        ("GET", "/journal/read"),
        ("GET", "/journal/day"),
        ("GET", "/activity/shot/:device/:id"),
        ("GET", "/denials"),
        ("GET", "/ops/query"),
        ("GET", "/ops/events"),
        ("POST", "/ops/capability"),
        ("POST", "/ops/heartbeat"),
        ("GET", "/ops/frames"),
        ("GET", "/ops/replay"),
        ("GET", "/ops/frames/pack"),
        ("GET", "/ops/health"),
        ("POST", "/ops/takeover"),
        ("GET", "/"),
        ("GET", "/favicon.ico"),
        ("GET", "/assets/icon.png"),
        ("GET", "/app"),
        ("GET", "/events"),
    ];

    /// The entry-local row that is not in the console inventory.
    const ENTRY_LOCAL_ADDITION: (&str, &str) = ("GET", "/entry/identity");

    /// One concrete path for a pattern: every `:name` segment becomes `x`.
    fn concrete(pattern: &str) -> String {
        pattern
            .split('/')
            .map(|segment| {
                if segment.starts_with(':') {
                    "x"
                } else {
                    segment
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// **EVERY CONSOLE ROUTE APPEARS EXACTLY ONCE.** The matrix and the inventory are two
    /// independent copies; each pair must name exactly one row, and each row must be one of the
    /// inventory or the one entry-local addition - no row is invented.
    #[test]
    fn every_console_route_appears_once_in_the_matrix() {
        assert_eq!(INVENTORY.len(), 55, "the inventory is 55 method+path pairs");
        for (method, path) in INVENTORY {
            let rows: Vec<&Route> = MATRIX
                .iter()
                .filter(|route| route.method.as_str() == *method && route.path == *path)
                .collect();
            assert_eq!(
                rows.len(),
                1,
                "{method} {path} appears {} times",
                rows.len()
            );
        }
        let known = |route: &Route| {
            INVENTORY
                .iter()
                .any(|(method, path)| route.method.as_str() == *method && route.path == *path)
                || (route.method.as_str() == ENTRY_LOCAL_ADDITION.0
                    && route.path == ENTRY_LOCAL_ADDITION.1)
        };
        for route in MATRIX {
            assert!(
                known(route),
                "{} {} is not in the inventory",
                route.method.as_str(),
                route.path
            );
        }
        assert_eq!(MATRIX.len(), INVENTORY.len() + 1);
    }

    /// **EVERY ROW HAS A CLASS AND A SLICE - NO PLACEHOLDER.** Ids are unique and well formed, the
    /// plan column agrees with the class (a refused row is carried by no slice; a local row is
    /// C3-1 or C3-2), and every slice is actually used.
    #[test]
    fn every_matrix_route_has_a_class_and_a_slice() {
        let mut ids = std::collections::BTreeSet::new();
        let mut pairs = std::collections::BTreeSet::new();
        for route in MATRIX {
            assert!(
                ids.insert(route.id.as_str()),
                "duplicate id {}",
                route.id.as_str()
            );
            assert!(
                pairs.insert((route.method.as_str(), route.path)),
                "duplicate pair {} {}",
                route.method.as_str(),
                route.path
            );
            assert!(route.path.starts_with('/'), "{}", route.path);
            let id = route.id.as_str();
            assert!(
                id.starts_with(|c: char| c.is_ascii_lowercase())
                    && id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.'),
                "{id}"
            );
            match route.class {
                RouteClass::Refused => assert_eq!(route.slice, Slice::Never, "{id}"),
                RouteClass::Local => {
                    assert!(matches!(route.slice, Slice::C3_1 | Slice::C3_2), "{id}")
                }
                RouteClass::Control | RouteClass::Target => assert!(
                    !matches!(route.slice, Slice::Never | Slice::C3_1 | Slice::C3_2),
                    "{id}"
                ),
            }
        }
        for slice in [
            Slice::C3_1,
            Slice::C3_2,
            Slice::C3_3,
            Slice::C3_4,
            Slice::C3_5,
            Slice::C3_6,
            Slice::Never,
        ] {
            assert!(
                MATRIX.iter().any(|route| route.slice == slice),
                "{slice:?} is unused"
            );
        }
        for class in [
            RouteClass::Local,
            RouteClass::Control,
            RouteClass::Target,
            RouteClass::Refused,
        ] {
            assert!(
                MATRIX.iter().any(|route| route.class == class),
                "{class:?} is unused"
            );
        }
    }

    /// **EVERY INVENTORY PAIR CLASSIFIES TO ITS OWN ROW.** This is what makes `/mcp/all` the
    /// aggregate route and not `/mcp/:id`: the literal row wins over the parameter.
    #[test]
    fn every_inventory_pair_classifies_to_its_own_row() {
        for (method, path) in INVENTORY {
            let method = Method::from_bytes(method.as_bytes()).expect("a method");
            let classified = classify(&method, &concrete(path))
                .unwrap_or_else(|error| panic!("{method} {path}: {error:?}"));
            let expected = MATRIX
                .iter()
                .find(|route| route.method == method && route.path == *path)
                .expect("the row exists");
            assert_eq!(classified.id, expected.id, "{method} {path}");
            assert_eq!(classified.class, expected.class, "{method} {path}");
        }
    }

    /// **THE PATH RULE RUNS BEFORE CLASSIFICATION.** Encoded, doubled, dotted, trailing-slash and
    /// non-ASCII paths are all refused - even a percent-encoded letter that would decode to a
    /// valid route (`/fl%65et`), because the entry must not have a second opinion about decoding.
    #[test]
    fn encoded_and_dotted_paths_are_refused_before_classification() {
        for path in [
            "/%2e%2e/fleet",
            "/%2E%2E/fleet",
            "/fleet/../tokens",
            "/fleet/./tokens",
            "//fleet",
            "/fleet/%2f",
            "/fleet/%2F",
            "/fleet/%5c",
            "/fleet/%5C",
            "/fleet\\",
            "/fleet/",
            "/fleet/%00",
            "/fl%65et",
            "/fléet",
            "/fleet\0",
        ] {
            assert_eq!(
                classify(&Method::GET, path),
                Err(RouteError::PathInvalid),
                "{path:?}"
            );
        }
        // The rule refuses spellings, not legitimate characters: a dot inside a file name and the
        // root itself are fine.
        for path in ["/", "/favicon.ico", "/assets/icon.png"] {
            assert!(validate_path(path).is_ok(), "{path}");
        }
    }

    /// **AN UNKNOWN PATH IS UNKNOWN FOR EVERY METHOD.** It is not a refusal and it is not
    /// "not routed": the matrix is the whole surface.
    #[test]
    fn a_well_formed_path_outside_the_matrix_is_unknown() {
        for (method, path) in [
            (Method::GET, "/nope"),
            (Method::GET, "/fleet/x/y"),
            (Method::POST, "/tokens/x/rotate/again"),
            (Method::POST, "/"),
            (Method::HEAD, "/fleet"),
            (Method::OPTIONS, "/fleet"),
            // Well formed (no encoding, no dot segment): unknown, and never echoed by an answer.
            (Method::GET, "/x<svg/onload=1>y"),
        ] {
            assert_eq!(
                classify(&method, path),
                Err(RouteError::Unknown),
                "{method} {path}"
            );
        }
    }

    /// **THE REFUSED ROW IS REFUSED WHATEVER THE CREDENTIAL.** The class is a property of the
    /// route, not of the request: a bearer token cannot change it (the door test proves the HTTP
    /// answer; this proves the classifier).
    #[test]
    fn the_device_channel_classifies_as_refused() {
        let classified = classify(&Method::GET, "/devices/abc/channel").expect("a row");
        assert_eq!(classified.id.as_str(), "devices.channel");
        assert_eq!(classified.class, RouteClass::Refused);
    }
}
