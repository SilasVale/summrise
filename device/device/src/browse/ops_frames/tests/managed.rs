//! The pinned managed pack.

use super::*;

#[test]
fn missing_pack_is_the_explicit_e6_empty_state() {
    let missing = TempInstall::new("no-pack");
    assert_eq!(require_managed_pack(None), Err(E6_NO_MANAGED_CHROME));
    assert_eq!(
        require_managed_pack(Some(&missing.root)),
        Err(E6_NO_MANAGED_CHROME)
    );
    let message = FrameEnvelope::e6().into_value();
    assert_eq!(message["empty_state"]["code"], "E6-no-managed-chrome");
    assert_eq!(message["empty_state"]["key"], "E6");
    assert_eq!(
        message["empty_state"]["detail"],
        "No managed Chrome pack on this machine. Install the pack to see a live viewport."
    );
    assert!(!message["empty_state"]["remedy"]
        .as_str()
        .unwrap()
        .is_empty());
    assert!(message.get("gap").is_none());
}

#[test]
fn a_present_managed_shell_is_accepted() {
    let install = TempInstall::new("with-pack");
    let shell = install.root.join("browser").join("current");
    std::fs::create_dir_all(&shell).unwrap();
    let binary = shell.join("chrome-headless-shell.exe");
    std::fs::write(&binary, b"pack").unwrap();
    assert_eq!(require_managed_pack(Some(&install.root)), Ok(binary));
    std::fs::write(shell.join("version"), format!("{MANAGED_PACK_VERSION}\n")).unwrap();
    assert_eq!(
        pack_version(&install.root).as_deref(),
        Some(MANAGED_PACK_VERSION)
    );
}
