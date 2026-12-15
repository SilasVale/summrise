//! The static page role's own route contract, independent of `docs/CONSOLE-ROUTES.md`.
//!
//! `route_paths` reads the same table its router is built from — `static_route_table` in
//! `static_page.rs` — so pinning its output pins the table. This test exists so the contract
//! survives the routes document: a path added, removed, reordered or duplicated in the table fails
//! here instead of silently changing what the device entry serves as the page. The console mounts
//! none of these paths since C5c-3.

use std::collections::HashSet;

use summrise_console_page::route_paths;

/// The exact current surface: the six public static-page paths in registration order.
/// `/` and `/app` both serve the page; the brand mark at `/favicon.ico`, `/assets/icon.png` and
/// the two tab faces follow.
const EXPECTED: &[&str] = &[
    "/",
    "/favicon.ico",
    "/assets/icon.png",
    "/assets/icon-16.png",
    "/assets/icon-32.png",
    "/app",
];

/// The full path set, order-sensitive: `route_paths` is built from the static table, and the
/// entry mounts the same ordered table.
#[test]
fn route_paths_is_the_exact_ordered_static_page_surface() {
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

/// The live stream (`/events`) and the login-code route (`/next`) belong to the device entry, not
/// to the static page role: the entry serves `/events` behind its own gate, and a `?code` query on
/// `/` is forwarded to the entry's `/next`. Neither may appear here, and `/` and `/app` must.
#[test]
fn route_paths_claims_both_page_paths_and_neither_the_events_nor_the_login_link_route() {
    let paths = route_paths();
    assert!(paths.contains(&"/"), "the page is served at /: {paths:?}");
    assert!(
        paths.contains(&"/app"),
        "the page is served at /app: {paths:?}"
    );
    assert!(
        !paths.contains(&"/events"),
        "/events is the entry's own gated stream, not a static page-role path: {paths:?}"
    );
    assert!(
        !paths.contains(&"/next"),
        "/next is the entry's login-code route, not a static page-role path: {paths:?}"
    );
}

/// The table is a constant, so the list is the same on every call: a caller
/// comparing or caching the registry must never see it flicker between calls.
#[test]
fn route_paths_is_deterministic_across_calls() {
    assert_eq!(route_paths(), route_paths());
}
