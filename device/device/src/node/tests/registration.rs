//! The status frame's registration.

use super::*;

#[test]
fn the_registration_is_the_capability_registry_in_order() {
    let registration = registration();
    assert!(registration.understood());

    let names: Vec<&str> = registration.names.iter().map(ServiceName::as_str).collect();
    let expected: Vec<&str> = summrise_core::registry::CAPABILITIES
        .iter()
        .map(|capability| capability.name)
        .collect();
    assert_eq!(names, expected);

    for capability in summrise_core::registry::CAPABILITIES {
        ServiceName::parse(capability.name)
            .unwrap_or_else(|error| panic!("capability {}: {error}", capability.name));
    }
}

#[test]
fn the_registration_carries_nothing_but_its_version_and_names() {
    let value = serde_json::to_value(registration()).expect("a registration is JSON");
    let object = value.as_object().expect("a registration is an object");
    let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["names", "v"]);

    let text = value.to_string();
    for forbidden in ["://", "workspace", "panel"] {
        assert!(
            !text.contains(forbidden),
            "the registration must not carry {forbidden:?}: {text}"
        );
    }
    assert!(
        !contains_64_hex_run(&text),
        "the registration must not carry a node id: {text}"
    );
}
