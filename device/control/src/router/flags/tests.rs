//! The flag parses' tests: the router is on unless exactly `0`, the signed route only on `1`.

use std::ffi::OsStr;

use super::{route_grant_enabled, router_enabled, ROUTER_FLAG};

#[test]
fn the_router_flag_is_on_unless_it_is_exactly_zero() {
    assert_eq!(ROUTER_FLAG, "SUMMRISE_P4_ROUTER");
    assert!(router_enabled(None), "unset is the default-on state");
    assert!(!router_enabled(Some(OsStr::new("0"))));
    assert!(router_enabled(Some(OsStr::new("1"))));
    assert!(
        router_enabled(Some(OsStr::new("true"))),
        "anything but exactly `0` is on"
    );
}

#[test]
fn the_route_grant_flag_is_off_unless_it_is_exactly_one() {
    assert!(route_grant_enabled(Some(OsStr::new("1"))));
    for off in [
        None,
        Some(OsStr::new("0")),
        Some(OsStr::new("true")),
        Some(OsStr::new("on")),
        Some(OsStr::new("")),
    ] {
        assert!(!route_grant_enabled(off), "{off:?} is not 1");
    }
}
