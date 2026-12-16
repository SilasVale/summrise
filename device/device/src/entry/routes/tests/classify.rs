//! The classifier: the path rule first, then the most specific row.

use super::*;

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

/// **S5 P4: THE DEVICE CHANNEL RETIRED.** The channel stack and its console route are gone, and
/// with them the matrix's `Refused` class: the old path is now an ordinary unknown path (the door
/// answers its closed 404 `entry_route_unknown`, proved by
/// `the_retired_device_channel_is_a_plain_404_at_entry`).
#[test]
fn the_retired_device_channel_is_unknown() {
    assert_eq!(
        classify(&Method::GET, "/devices/abc/channel"),
        Err(RouteError::Unknown),
        "no row names the retired device channel"
    );
}

/// **C5e: THE INSTALLER ROWS RETIRED WITH THE CONSOLE.** The console crate owned `/installer`
/// and `/installer/download`; the two matrix rows are gone, so both paths are ordinary unknown
/// paths (the door answers its closed 404 `entry_route_unknown`, proved by
/// `the_retired_installer_routes_are_a_plain_404_at_entry`). No replacement hub read path exists;
/// the page keeps its failed-read state until M5/R1.
#[test]
fn the_retired_installer_routes_are_unknown() {
    for path in ["/installer", "/installer/download"] {
        assert_eq!(
            classify(&Method::GET, path),
            Err(RouteError::Unknown),
            "no row names the retired installer path {path}"
        );
    }
}
