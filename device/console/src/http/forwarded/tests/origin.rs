//! Origin derivation and matching.

use super::*;
use crate::http::ALLOWED_ORIGINS_ENV;

/// G-U5/G-U6/G-U7/G-U16: comparison is whole-string, ASCII case-insensitive,
/// trailing-slash tolerant, port-literal, and an env list replaces (never
/// augments) host derivation.
#[test]
fn csrf_pure_origin_comparison_rules() {
    let allowed = [CSRF_GOOD_ORIGIN.to_owned()];
    let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "https://console.test/")]);
    assert!(
        csrf_origin_ok(
            &csrf_verb("POST"),
            &pass,
            false,
            Some(&allowed),
            false,
            false
        ),
        "G-U5: a trailing slash on Origin is ignored"
    );
    let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "HTTPS://CONSOLE.TEST")]);
    assert!(
        csrf_origin_ok(
            &csrf_verb("POST"),
            &pass,
            false,
            Some(&allowed),
            false,
            false
        ),
        "G-U6: comparison ignores ASCII case"
    );
    let ported = ["https://console.test:7738".to_owned()];
    let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_GOOD_ORIGIN)]);
    assert!(
        !csrf_origin_ok(
            &csrf_verb("POST"),
            &headers,
            false,
            Some(&ported),
            false,
            false
        ),
        "G-U7: ports compare literally; no default-port normalisation"
    );
    let headers = csrf_map(&[
        ("cookie", CSRF_COOKIE),
        ("host", "console.test"),
        ("origin", "http://console.test"),
    ]);
    assert!(
        !csrf_origin_ok(
            &csrf_verb("POST"),
            &headers,
            false,
            Some(&allowed),
            false,
            false
        ),
        "G-U16: the derived origin is not consulted when an env list is set"
    );
}

/// G-U17: host derivation carries the port and the forwarded-proto signal.
#[test]
fn csrf_pure_host_derivation() {
    let headers = csrf_map(&[
        ("cookie", CSRF_COOKIE),
        ("host", "h:8443"),
        ("x-forwarded-proto", "https"),
        ("origin", "https://h:8443"),
    ]);
    assert!(
        csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
        "G-U17: derived https://h:8443 matches the Origin"
    );
    let headers = csrf_map(&[
        ("cookie", CSRF_COOKIE),
        ("host", "h:8443"),
        ("origin", "https://h:8443"),
    ]);
    assert!(
        !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
        "without the https signal the derived scheme is http, so https Origin refuses"
    );
}

/// G-E1..G-E5: the allowed-origins env parser.
#[test]
fn csrf_allowed_origins_env_parsing() {
    assert_eq!(parse_allowed_origins(None).unwrap(), None, "G-E1");
    assert_eq!(
        parse_allowed_origins(Some(
            "  https://a.example , https://b.example:8443/ ".to_owned()
        ))
        .unwrap(),
        Some(vec![
            "https://a.example".to_owned(),
            "https://b.example:8443".to_owned()
        ]),
        "G-E2: trim each entry and strip the trailing slash"
    );
    for raw in ["", " , ", "   "] {
        assert_eq!(
            parse_allowed_origins(Some(raw.to_owned())).unwrap(),
            None,
            "G-E3: {raw:?} is unset semantics"
        );
    }
    let bare_host = parse_allowed_origins(Some("a.example".to_owned()));
    assert!(
        matches!(
            bare_host,
            Err(StartupError::EnvValue {
                name: ALLOWED_ORIGINS_ENV,
                ..
            })
        ),
        "G-E4: a bare host without scheme fails startup naming the env var: {bare_host:?}"
    );
    for raw in [
        "https://a.example/path",
        "https://a.example?x=1",
        "ftp://a.example",
        "https://",
    ] {
        assert!(
            matches!(
                parse_allowed_origins(Some(raw.to_owned())),
                Err(StartupError::EnvValue { .. })
            ),
            "G-E5: {raw} is not a bare scheme://authority origin"
        );
    }
}
