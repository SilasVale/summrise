//! The node view and its panel door.

use super::*;

#[test]
fn the_node_id_is_the_identity_files_public_key() {
    let (dir, data) = data_dir("node-id-from-identity");
    let config = config(&dir, data, 7_737);
    let identity =
        crate::identity::load_or_mint(&config.data).expect("the fixture identity is minted");

    let node = Node::from_config(&config).expect("the node view is derived");

    assert_eq!(node.id().as_str(), identity.public_hex());
    assert_eq!(node.panel().local_origin(), "http://127.0.0.1:7737");
}

#[test]
fn the_panel_address_is_the_panel_scheme_over_the_node_id() {
    let id = node_id();
    let panel = NodePanel { port: 7_737 };

    assert_eq!(panel.uri(&id), format!("panel://{id}"));
    assert_eq!(panel.local_origin(), "http://127.0.0.1:7737");

    // The A3 ADR fact: a node id is a valid service name, so `mcp://<node id>` is expressible.
    ServiceName::parse(id.as_str()).expect("a node id is a service name");

    // The address is derived, never registered.
    let registration = registration();
    assert!(
        registration
            .names
            .iter()
            .all(|name| name.as_str() != panel.uri(&id)),
        "the panel address must not be a registered service"
    );
    assert!(
        registration
            .names
            .iter()
            .all(|name| !name.as_str().starts_with("panel")),
        "no registered service may claim the panel scheme"
    );
}

#[test]
fn building_a_node_never_mints_an_identity() {
    let (dir, data) = data_dir("node-no-identity");
    let config = config(&dir, data, 7_737);
    let identity_path = config.data.join(crate::identity::IDENTITY_FILE);

    let error = Node::from_config(&config).expect_err("a node with no identity is refused");

    match error {
        NodeError::NoIdentity { path } => assert_eq!(path, identity_path),
        other => panic!("expected NoIdentity, got {other:?}"),
    }
    assert!(
        !identity_path.exists(),
        "deriving the view must not mint an identity"
    );
}
