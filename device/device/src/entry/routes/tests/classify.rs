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

/// **THE REFUSED ROW IS REFUSED WHATEVER THE CREDENTIAL.** The class is a property of the
/// route, not of the request: a bearer token cannot change it (the door test proves the HTTP
/// answer; this proves the classifier).
#[test]
fn the_device_channel_classifies_as_refused() {
    let classified = classify(&Method::GET, "/devices/abc/channel").expect("a row");
    assert_eq!(classified.id.as_str(), "devices.channel");
    assert_eq!(classified.class, RouteClass::Refused);
}
