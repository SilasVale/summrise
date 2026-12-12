//! Console tests: the node identity check the channel and the mesh share.

use super::*;

#[test]
fn the_channel_and_the_mesh_use_one_id_when_the_node_check_is_on() {
    let _env = node_env(Some("1"));
    let (_dir, config, node_id) = node_link("node-check-same", true);
    let node_id = node_id.expect("the fixture minted an identity");

    let endpoint = ConsoleEndpoint::from_config(&config)
        .expect("the channel and the node present one id")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.device_id, node_id,
        "the channel id is the node's own id"
    );
}

#[test]
fn a_mismatched_identity_is_refused_when_the_node_check_is_on() {
    let _env = node_env(Some("1"));
    let (dir, config, node_id) = node_link("node-check-mismatch", true);
    let node_id = node_id.expect("the fixture minted an identity");
    let channel_id = "ab".repeat(32);
    write_token_file(&dir, &channel_id);

    let error = ConsoleEndpoint::from_config(&config).expect_err("two ids are refused");
    let token_file = config
        .console_token_file
        .clone()
        .expect("the fixture configured a token file");
    let identity_file = config.data.join(crate::identity::IDENTITY_FILE);
    match &error {
        ConsoleError::IdentityMismatch {
            channel_id: named_channel,
            channel_file,
            node_id: named_node,
            identity_file: named_identity,
        } => {
            assert_eq!(named_channel, &channel_id);
            assert_eq!(channel_file, &token_file);
            assert_eq!(named_node, &node_id);
            assert_eq!(named_identity, &identity_file);
        }
        other => panic!("expected IdentityMismatch, got {other:?}"),
    }
    let message = error.to_string();
    assert!(
        message.contains(&channel_id),
        "the refusal names the channel id: {message}"
    );
    assert!(
        message.contains(&node_id),
        "the refusal names the node id: {message}"
    );
    assert!(
        message.contains(&token_file.display().to_string()),
        "the refusal names the token file: {message}"
    );
    assert!(
        message.contains(&identity_file.display().to_string()),
        "the refusal names the identity file: {message}"
    );
    assert!(
        !config.data.join("events.jsonl").exists(),
        "a startup refusal writes no audit row"
    );
}

#[test]
fn a_missing_identity_is_refused_when_the_node_check_is_on() {
    let _env = node_env(Some("1"));
    let (_dir, config, node_id) = node_link("node-check-missing", false);
    assert!(node_id.is_none(), "the fixture minted nothing");
    let identity_file = config.data.join(crate::identity::IDENTITY_FILE);
    let token_file = config
        .console_token_file
        .clone()
        .expect("the fixture configured a token file");

    let error = ConsoleEndpoint::from_config(&config).expect_err("no identity is refused");
    match &error {
        ConsoleError::NodeIdentity {
            channel_id,
            channel_file,
            source,
        } => {
            assert_eq!(channel_id, &device_id());
            assert_eq!(channel_file, &token_file);
            assert!(
                matches!(source, crate::node::NodeError::NoIdentity { path } if path == &identity_file),
                "the source is the missing identity: {source}"
            );
        }
        other => panic!("expected NodeIdentity, got {other:?}"),
    }
    assert!(
        !identity_file.exists(),
        "the check reads the identity, it never mints one"
    );
    let message = error.to_string();
    assert!(
        message.contains(&device_id()),
        "the refusal names the channel id: {message}"
    );
    assert!(
        message.contains(&token_file.display().to_string()),
        "the refusal names the token file: {message}"
    );
    assert!(
        message.contains(&identity_file.display().to_string()),
        "the refusal names the identity file: {message}"
    );
}

#[test]
fn the_check_is_off_by_default() {
    let _env = node_env(None);
    let (dir, config, node_id) = node_link("node-check-off", true);
    assert!(node_id.is_some(), "the fixture minted an identity");
    let channel_id = "ab".repeat(32);
    write_token_file(&dir, &channel_id);

    let endpoint = ConsoleEndpoint::from_config(&config)
        .expect("with the check off, today's behavior is kept")
        .expect("the console link is configured");
    assert_eq!(
        endpoint.device_id, channel_id,
        "the channel id is used as before"
    );

    // Only the literal "1" turns the check on: no trimming, no case folding.
    for value in [
        None,
        Some(""),
        Some("0"),
        Some("true"),
        Some("on"),
        Some(" 1"),
        Some("1 "),
    ] {
        assert!(!node_check_from(value), "{value:?} is not the literal 1");
    }
    assert!(node_check_from(Some("1")));
}

#[test]
fn the_refusal_names_no_secret() {
    let _env = node_env(Some("1"));
    let (dir, config, _node_id) = node_link("node-check-secret", true);
    write_token_file(&dir, &"ab".repeat(32));
    let seed = fs::read_to_string(config.data.join(crate::identity::IDENTITY_FILE))
        .expect("the fixture identity is readable")
        .trim()
        .to_owned();
    assert_eq!(seed.len(), 64, "the identity file holds the seed in hex");

    let error = ConsoleEndpoint::from_config(&config).expect_err("two ids are refused");
    let message = error.to_string();
    assert!(
        !message.contains(&token()),
        "the channel token must not be in the message: {message}"
    );
    assert!(
        !message.contains(&seed),
        "the identity seed must not be in the message: {message}"
    );
    // Debug is what a panic or a log line would print, so it is held to the same rule.
    let debug = format!("{error:?}");
    assert!(
        !debug.contains(&token()),
        "the channel token must not be in the debug form: {debug}"
    );
    assert!(
        !debug.contains(&seed),
        "the identity seed must not be in the debug form: {debug}"
    );
}
