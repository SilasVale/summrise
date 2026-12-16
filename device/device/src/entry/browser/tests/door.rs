//! The flag decision, as one pure function.

use super::*;

#[test]
fn the_browser_entry_flag_is_on_unless_explicitly_disabled() {
    assert!(
        p5_entry_from(None),
        "unset is the default deployment: mounted"
    );
    assert!(p5_entry_from(Some("1")));
    assert!(p5_entry_from(Some("true")));
    assert!(p5_entry_from(Some("")));
    assert!(!p5_entry_from(Some("0")), "the explicit kill switch");
}

/// The browser call door pins the **resolved** root anchor the hub boot opened with, not a
/// second build-pin derivation: a placeholder build with a configured anchor would otherwise
/// either leave the door off or verify against the wrong root.
#[test]
fn from_config_pins_the_resolved_anchor_and_refuses_without_one() {
    let dir = crate::test_support::TempDir::new("browser-anchor");
    let anchor = root().verifying_key();
    let mut config = crate::entry::test_support::config(dir.as_ref());
    config.mesh_broker = Some("http://127.0.0.1:8080".to_owned());

    assert!(
        from_config(&config, None, None).is_none(),
        "without a resolved root anchor the browser door stays off"
    );
    let entry = from_config(&config, None, Some(anchor))
        .expect("a resolved anchor and a mesh link arm the browser door");
    assert_eq!(
        entry.subkey.root_key, anchor,
        "the door pins the resolved anchor, not the build pin"
    );
    assert_eq!(
        entry.subkey.min_epoch,
        crate::node::process_min_epoch(),
        "the browser door chains under the process floor"
    );
}
