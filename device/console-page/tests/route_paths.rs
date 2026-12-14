//! The page role's own route contract, independent of `docs/CONSOLE-ROUTES.md`.
//!
//! `route_paths` reads the same tables its routers are built from —
//! `static_route_table` in `static_page.rs`, in registration order, followed by
//! `events_route_table` in `events.rs` — so pinning its output pins the tables.
//! This test exists so the contract survives the routes document: a path added,
//! removed, reordered or duplicated in either table fails here instead of
//! silently changing what the routers register.

use std::collections::HashSet;

use summrise_console_page::route_paths;

/// The exact current surface: the six public static-page paths in registration
/// order, then the one live-stream path. `/` and `/app` both serve the page;
/// `/events` is the only page-role route that is not public.
const EXPECTED: &[&str] = &[
    "/",
    "/favicon.ico",
    "/assets/icon.png",
    "/assets/icon-16.png",
    "/assets/icon-32.png",
    "/app",
    "/events",
];

/// The full path set, order-sensitive: `route_paths` is built by chaining the
/// static table and then the events table, and its caller in
/// `summrise-console` (`Console::registered_route_paths`) relies on that order.
#[test]
fn route_paths_is_the_exact_ordered_page_role_surface() {
    assert_eq!(route_paths(), EXPECTED);
}

/// No path is registered twice, and every path is an absolute, non-empty one:
/// a duplicate would mean two handlers claim one URL, and a relative or empty
/// entry could never be routed.
#[test]
fn route_paths_has_no_duplicates_and_every_path_is_absolute() {
    let paths = route_paths();
    let unique: HashSet<&str> = paths.iter().copied().collect();
    assert_eq!(unique.len(), paths.len(), "duplicate paths: {paths:?}");
    for path in &paths {
        assert!(!path.is_empty(), "an empty path can never be routed");
        assert!(
            path.starts_with('/'),
            "a page-role path is absolute: {path:?}"
        );
    }
}

/// The static page paths come first and `/events` follows them, exactly once:
/// the static router carries no `/events` (the stream needs a `PageSource`),
/// so the events table is appended after the static table, never interleaved.
#[test]
fn route_paths_puts_events_after_the_static_page_paths() {
    let paths = route_paths();
    let (static_paths, events_paths) = paths.split_at(EXPECTED.len() - 1);
    assert_eq!(static_paths, &EXPECTED[..EXPECTED.len() - 1]);
    assert_eq!(events_paths, ["/events"]);
    assert_eq!(
        paths.iter().filter(|path| **path == "/events").count(),
        1,
        "/events is registered by the page role exactly once: {paths:?}"
    );
}

/// `/` and `/app` both serve the page, and the login-link redeem route is not
/// this crate's to register: a `?code` query on `/` is forwarded to `/next`,
/// but `/next` itself belongs to the control role's `login_link` handler, so
/// it must stay out of the page role's list.
#[test]
fn route_paths_serves_root_and_app_without_claiming_the_login_link_route() {
    let paths = route_paths();
    assert!(paths.contains(&"/"), "the page is served at /: {paths:?}");
    assert!(
        paths.contains(&"/app"),
        "the page is served at /app: {paths:?}"
    );
    assert!(
        !paths.contains(&"/next"),
        "/next is the control role's login-link route, not a page-role path: {paths:?}"
    );
}

/// The tables are constants, so the list is the same on every call: a caller
/// comparing or caching the registry must never see it flicker between calls.
#[test]
fn route_paths_is_deterministic_across_calls() {
    assert_eq!(route_paths(), route_paths());
}
