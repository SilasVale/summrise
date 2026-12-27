//! The host facts' tests: the fact documents and the platform samplers.
//!
//! Split from `host.rs` (fourth cut, the last). It is the same module, `host::tests`, moved to
//! a file; `use super::*;` still reaches the parent.

/// The CPU sampler answers on a machine that has a `/proc/stat`, and the value is a percentage.
#[cfg(not(windows))]
#[test]
fn the_cpu_sample_is_a_percentage_of_a_real_machine() {
    let percent = cpu_percent().expect("this machine has /proc/stat");
    assert!(percent <= 100, "a share cannot exceed the whole: {percent}");
}
use super::*;

use crate::test_support::TempDir;

/// Write one generation's sidecar under a temp install.
fn write_sidecar(install: &Path, generation: &str, sidecar: &str) {
    let directory = install.join("baseline").join(generation);
    std::fs::create_dir_all(&directory).expect("the generation directory is creatable");
    std::fs::write(directory.join("baseline.json"), sidecar).expect("the sidecar is writable");
}

/// Write the launcher's swap result under a temp install.
fn write_swap_result(install: &Path, result: &str) {
    std::fs::create_dir_all(install).expect("the install directory is creatable");
    std::fs::write(crate::update::swap_result_path(install), result)
        .expect("the swap result is writable");
}

/// Write the launcher's repair log under a temp install.
fn write_repair_log(install: &Path, log: &str) {
    std::fs::create_dir_all(install).expect("the install directory is creatable");
    std::fs::write(install.join(crate::store::REPAIR_LOG_FILE), log)
        .expect("the repair log is writable");
}

/// One line of the launcher's repair log, as `append_repair_record` writes it.
fn repair_line(ts_ms: u64, from: &str, sha256: &str) -> String {
    format!(r#"{{"ts_ms":{ts_ms},"kind":"repaired","from":"{from}","sha256":"{sha256}"}}"#)
}

/// Write a versioned install's pointer, as `commit_version` does.
fn write_pointer(install: &Path, text: &str) {
    std::fs::create_dir_all(install).expect("the install directory is creatable");
    std::fs::write(install.join(crate::update::CURRENT_POINTER), text)
        .expect("the pointer is writable");
}

/// Write one version's signed sidecar, as `commit_version` does.
fn write_version_sidecar(install: &Path, name: &str, sidecar: &str) {
    let directory = crate::update::version_dir(install, name);
    std::fs::create_dir_all(&directory).expect("the version directory is creatable");
    std::fs::write(directory.join(crate::update::VERSION_SIDECAR), sidecar)
        .expect("the version sidecar is writable");
}

#[test]
fn a_versioned_pointer_overrides_the_stale_baseline_current() {
    let dir = TempDir::new("update-state-pointer-override");
    let install = dir.join("install");
    // The baseline sidecar was last rotated at 2.0.19; the pointer-only upgrade to 2.0.31
    // never touched it. Report the running release, not the frozen generation.
    write_sidecar(
        &install,
        "current",
        r#"{"version":"2.0.19","channel":"stable","sha256":"00","signature":"00"}"#,
    );
    write_pointer(&install, "2.0.31\n");
    write_version_sidecar(
        &install,
        "2.0.31",
        r#"{"version":"2.0.31","channel":"canary","sha256":"11","signature":"11"}"#,
    );

    let update = update_state(&install);
    assert_eq!(
        update,
        serde_json::json!({
            "current": { "version": "2.0.31", "channel": "canary" },
            "previous": null,
            "pending": null,
            "last_swap": null,
            "repairs": [],
        }),
        "{update}"
    );
    // Only version and channel cross into the facts; the launcher's evidence does not.
    assert!(update["current"].get("sha256").is_none(), "{update}");
    assert!(update["current"].get("signature").is_none(), "{update}");
}

#[test]
fn a_pointer_with_versions_prefix_and_crlf_names_the_running_release() {
    for spelling in ["versions\\2.0.31\r\n", "versions/2.0.31\n", "2.0.31\r\n"] {
        let dir = TempDir::new("update-state-pointer-spelling");
        let install = dir.join("install");
        write_sidecar(
            &install,
            "current",
            r#"{"version":"2.0.19","channel":"stable"}"#,
        );
        write_pointer(&install, spelling);
        write_version_sidecar(
            &install,
            "2.0.31",
            r#"{"version":"2.0.31","channel":"canary"}"#,
        );

        let update = update_state(&install);
        assert_eq!(
            update["current"]["version"], "2.0.31",
            "{spelling:?}: {update}"
        );
        assert_eq!(
            update["current"]["channel"], "canary",
            "{spelling:?}: {update}"
        );
    }
}

#[test]
fn a_valid_pointer_with_a_missing_or_malformed_version_sidecar_is_null() {
    let dir = TempDir::new("update-state-pointer-bad-sidecar");
    let install = dir.join("install");
    write_sidecar(
        &install,
        "current",
        r#"{"version":"2.0.19","channel":"stable"}"#,
    );
    write_pointer(&install, "2.0.31\n");

    // (a) a valid pointer with no `versions/` directory at all.
    let update = update_state(&install);
    assert!(update["current"].is_null(), "{update}");
    assert_ne!(update["current"]["version"], "2.0.19", "{update}");

    // (b) a torn sidecar is unreadable, not a reason to fall back to the stale baseline.
    write_version_sidecar(&install, "2.0.31", r#"{"version":"2.0.3"#);
    let update = update_state(&install);
    assert!(update["current"].is_null(), "{update}");
    assert_ne!(update["current"]["version"], "2.0.19", "{update}");
}

#[test]
fn an_invalid_pointer_falls_back_to_the_legacy_generation_state() {
    for pointer in ["..\n", "", "2.0.19\n2.0.31\n", "versions/../2.0.31\n"] {
        let dir = TempDir::new("update-state-invalid-pointer");
        let install = dir.join("install");
        write_sidecar(
            &install,
            "current",
            r#"{"version":"2.0.19","channel":"stable"}"#,
        );
        write_pointer(&install, pointer);

        let update = update_state(&install);
        assert_eq!(
            update["current"]["version"], "2.0.19",
            "{pointer:?}: {update}"
        );
        assert_eq!(
            update["current"]["channel"], "stable",
            "{pointer:?}: {update}"
        );
    }
}

#[test]
fn the_three_generations_report_their_version_and_channel() {
    let dir = TempDir::new("update-state-generations");
    let install = dir.join("install");
    write_sidecar(
        &install,
        "current",
        r#"{"version":"0.3.29","channel":"stable","sha256":"00","signature":"00"}"#,
    );
    write_sidecar(
        &install,
        "previous",
        r#"{"version":"0.3.28","channel":"stable","sha256":"00","signature":"00"}"#,
    );
    write_sidecar(
        &install,
        "pending",
        r#"{"version":"0.3.30","channel":"canary","sha256":"00","signature":"00"}"#,
    );

    // The whole document equals: the sha256 and signature are not copied to the facts.
    assert_eq!(
        update_state(&install),
        serde_json::json!({
            "current": { "version": "0.3.29", "channel": "stable" },
            "previous": { "version": "0.3.28", "channel": "stable" },
            "pending": { "version": "0.3.30", "channel": "canary" },
            "last_swap": null,
            "repairs": [],
        })
    );
}

/// The launcher's rollback target is previous.txt; baseline/previous/baseline.json is a legacy
/// generation that forward-only version swaps never rotate. The field must follow the pointer.
#[test]
fn previous_is_the_pointer_version_not_the_stale_baseline_sidecar() {
    let dir = TempDir::new("update-state-previous-pointer");
    let install = dir.join("install");
    write_sidecar(
        &install,
        "previous",
        r#"{"version":"2.0.17","channel":"stable","sha256":"00","signature":"00"}"#,
    );
    std::fs::write(install.join("previous.txt"), b"2.0.41\n").expect("the pointer is writable");
    let version_dir = install.join("versions").join("2.0.41");
    std::fs::create_dir_all(&version_dir).expect("the version dir is creatable");
    std::fs::write(
        version_dir.join("summrise-device.json"),
        r#"{"version":"2.0.41","channel":"canary","sha256":"00","signature":"00"}"#,
    )
    .expect("the version sidecar is writable");

    assert_eq!(
        update_state(&install),
        serde_json::json!({
            "current": null,
            "previous": { "version": "2.0.41", "channel": "canary" },
            "pending": null,
            "last_swap": null,
            "repairs": [],
        }),
        "the wire shape is unchanged; only the previous values follow the pointer"
    );
}

#[test]
fn one_malformed_sidecar_is_null_while_the_others_report() {
    let dir = TempDir::new("update-state-malformed");
    let install = dir.join("install");
    write_sidecar(
        &install,
        "current",
        r#"{"version":"0.3.29","channel":"stable"}"#,
    );
    write_sidecar(
        &install,
        "previous",
        r#"{"version":"0.3.28","channel":"stable"}"#,
    );
    // A torn write: the file is there, the document is not.
    write_sidecar(&install, "pending", r#"{"version":"0.3.3"#);

    let update = update_state(&install);
    assert_eq!(update["current"]["version"], "0.3.29");
    assert_eq!(update["previous"]["version"], "0.3.28");
    assert!(update["pending"].is_null(), "{update}");
}

#[test]
fn a_sidecar_without_a_channel_is_null() {
    let dir = TempDir::new("update-state-missing-field");
    let install = dir.join("install");
    write_sidecar(&install, "current", r#"{"version":"0.3.29"}"#);

    let update = update_state(&install);
    assert!(update["current"].is_null(), "{update}");
}

#[test]
fn a_missing_baseline_directory_is_three_nulls() {
    let dir = TempDir::new("update-state-no-baseline");
    let install = dir.join("install");
    std::fs::create_dir_all(&install).expect("the install directory is creatable");

    assert_eq!(
        update_state(&install),
        serde_json::json!({
            "current": null,
            "previous": null,
            "pending": null,
            "last_swap": null,
            "repairs": [],
        })
    );
}

#[test]
fn an_install_path_that_does_not_exist_does_not_panic() {
    let dir = TempDir::new("update-state-nonexistent");
    let update = update_state(&dir.join("not-an-install"));
    assert!(update["current"].is_null(), "{update}");
    assert!(update["previous"].is_null(), "{update}");
    assert!(update["pending"].is_null(), "{update}");
}

#[test]
fn an_applied_swap_result_parses_without_its_digest() {
    let dir = TempDir::new("last-swap-applied");
    let install = dir.join("install");
    write_swap_result(
        &install,
        r#"{"outcome":"applied","version":"0.3.30","sha256":"aa","at_ms":1700000000000}"#,
    );

    let update = update_state(&install);
    assert_eq!(
        update["last_swap"],
        serde_json::json!({
            "outcome": "applied",
            "version": "0.3.30",
            "at_ms": 1700000000000_u64,
        })
    );
    assert!(
        update["last_swap"].get("sha256").is_none(),
        "the launcher's digest is not copied to the facts: {update}"
    );
}

#[test]
fn a_rolled_back_swap_result_carries_its_version_and_reason() {
    let dir = TempDir::new("last-swap-rolled-back");
    let install = dir.join("install");
    write_swap_result(
        &install,
        concat!(
            r#"{"outcome":"rolled_back","version":"0.3.30","sha256":"aa","at_ms":1700000000001,"#,
            r#""reason":"the new build did not answer the health probe"}"#,
        ),
    );

    assert_eq!(
        update_state(&install)["last_swap"],
        serde_json::json!({
            "outcome": "rolled_back",
            "version": "0.3.30",
            "at_ms": 1700000000001_u64,
            "reason": "the new build did not answer the health probe",
        })
    );
}

#[test]
fn a_refused_swap_result_keeps_its_reason_and_no_version() {
    let dir = TempDir::new("last-swap-refused");
    let install = dir.join("install");
    write_swap_result(
        &install,
        concat!(
            r#"{"outcome":"refused","sha256":"aa","at_ms":1700000000002,"#,
            r#""reason":"the staged sidecar was not signed for this channel"}"#,
        ),
    );

    let update = update_state(&install);
    assert_eq!(
        update["last_swap"],
        serde_json::json!({
            "outcome": "refused",
            "at_ms": 1700000000002_u64,
            "reason": "the staged sidecar was not signed for this channel",
        })
    );
    assert!(
        update["last_swap"].get("version").is_none(),
        "a refusal names no version: {update}"
    );
}

#[test]
fn a_torn_swap_result_is_null_while_the_generations_report() {
    let dir = TempDir::new("last-swap-torn");
    let install = dir.join("install");
    write_sidecar(
        &install,
        "current",
        r#"{"version":"0.3.29","channel":"stable"}"#,
    );
    // The launcher writes the result atomically; half a document is not an answer.
    write_swap_result(&install, r#"{"outcome":"applied","version":"0.3.3"#);

    let update = update_state(&install);
    assert!(update["last_swap"].is_null(), "{update}");
    assert_eq!(update["current"]["version"], "0.3.29");
    assert!(update["previous"].is_null(), "{update}");
    assert_eq!(update["repairs"], serde_json::json!([]));
}

#[test]
fn three_repairs_report_newest_first() {
    let dir = TempDir::new("repairs-three");
    let install = dir.join("install");
    let log = [
        repair_line(1700000000000, "baseline", "aa"),
        repair_line(1700000000100, "previous", "bb"),
        repair_line(1700000000200, "baseline", "cc"),
    ]
    .join("\n")
        + "\n";
    write_repair_log(&install, &log);

    assert_eq!(
        update_state(&install)["repairs"],
        serde_json::json!([
            { "at_ms": 1700000000200_u64, "from": "baseline", "sha256": "cc" },
            { "at_ms": 1700000000100_u64, "from": "previous", "sha256": "bb" },
            { "at_ms": 1700000000000_u64, "from": "baseline", "sha256": "aa" },
        ])
    );
}

#[test]
fn a_half_written_last_repair_is_not_counted() {
    let dir = TempDir::new("repairs-torn");
    let install = dir.join("install");
    let mut log = String::new();
    log.push_str(&repair_line(1700000000000, "baseline", "aa"));
    log.push('\n');
    log.push_str(&repair_line(1700000000100, "previous", "bb"));
    log.push('\n');
    // An append in flight: the line is there, its newline is not.
    log.push_str(r#"{"ts_ms":1700000000200,"kind":"repaired","from":"baseline","sha256":"c"#);
    write_repair_log(&install, &log);

    assert_eq!(
        update_state(&install)["repairs"],
        serde_json::json!([
            { "at_ms": 1700000000100_u64, "from": "previous", "sha256": "bb" },
            { "at_ms": 1700000000000_u64, "from": "baseline", "sha256": "aa" },
        ])
    );
}

#[test]
fn ten_repairs_report_the_newest_five() {
    let dir = TempDir::new("repairs-ten");
    let install = dir.join("install");
    let log = (0..10)
        .map(|index| repair_line(1700000000000 + index, "baseline", &format!("{index:02}")))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write_repair_log(&install, &log);

    let repairs = update_state(&install)["repairs"].clone();
    assert_eq!(
        repairs.as_array().map(|records| records.len()),
        Some(5),
        "{repairs}"
    );
    let expected: Vec<serde_json::Value> = (5..10)
        .rev()
        .map(|index| {
            serde_json::json!({
                "at_ms": 1700000000000_u64 + index,
                "from": "baseline",
                "sha256": format!("{index:02}"),
            })
        })
        .collect();
    assert_eq!(repairs, serde_json::Value::Array(expected));
}

#[test]
fn a_repair_line_with_another_kind_or_source_is_skipped() {
    let dir = TempDir::new("repairs-unknown-kind");
    let install = dir.join("install");
    let log = [
        r#"{"ts_ms":1700000000100,"kind":"something-else","from":"baseline","sha256":"aa"}"#
            .to_owned(),
        r#"{"ts_ms":1700000000200,"kind":"repaired","from":"elsewhere","sha256":"bb"}"#.to_owned(),
        // A repair the app's own reader accepts still counts beside them.
        repair_line(1700000000300, "previous", "cc"),
    ]
    .join("\n")
        + "\n";
    write_repair_log(&install, &log);

    assert_eq!(
        update_state(&install)["repairs"],
        serde_json::json!([
            { "at_ms": 1700000000300_u64, "from": "previous", "sha256": "cc" },
        ])
    );
}

#[test]
fn the_facts_report_the_installed_shell_and_its_digest() {
    let dir = std::env::temp_dir().join(format!("summrise-shell-facts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the fixture install is creatable");

    // No shell beside the app: the fact says so rather than naming an empty digest.
    let absent = shell_state(&dir);
    assert_eq!(absent["present"], serde_json::json!(false), "{absent}");

    std::fs::write(dir.join("summrise-shell.exe"), b"a tray binary")
        .expect("the fixture shell is writable");
    let present = shell_state(&dir);
    assert_eq!(present["present"], serde_json::json!(true), "{present}");
    assert_eq!(
        present["bytes"],
        serde_json::json!(13),
        "the size is the file's: {present}"
    );
    assert_eq!(
        present["sha256"].as_str().map(str::len),
        Some(64),
        "a digest, in the same hex the release documents use: {present}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// **A VERSIONED INSTALL'S EXECUTABLE IS ONE LEVEL BELOW ITS ROOT, AND THE FACTS READ THE ROOT
/// (measured 2026-11-10).** `summrise-device.exe` runs from `<install>/versions/<name>/` on every
/// machine this product ships, so `current_exe().parent()` is the version directory — and the shell
/// file, the baseline generations and the swap result are all one level above it. Measured on a live
/// machine: the tray was at `<install>\summrise-shell.exe` (1,514,496 bytes) while `/api/host` said
/// `shell.present: false`, which is exactly the fact that makes "is the tray installed?" unanswerable.
/// The reader is `updater::install_root_of`, and this test is the shape it has to get right.
#[test]
fn a_versioned_installs_facts_read_the_root_not_the_version_directory() {
    let dir = std::env::temp_dir().join(format!("summrise-versioned-facts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let install = dir.join("install");
    let version = install.join("versions").join("1.2.3");
    std::fs::create_dir_all(&version).expect("the version directory is creatable");
    std::fs::write(install.join(crate::update::CURRENT_POINTER), "1.2.3\n")
        .expect("the pointer is writable");
    std::fs::write(install.join("summrise-shell.exe"), b"a tray binary")
        .expect("the fixture shell is writable");
    std::fs::write(version.join("summrise-device.exe"), b"the app")
        .expect("the fixture app is writable");

    // The proxy for "where the facts look" is the same function the facts use.
    let root = install_root_of_dir(&version);
    assert_eq!(root, install, "the root is above versions/");
    let shell = shell_state(&root);
    assert_eq!(
        shell["present"],
        serde_json::json!(true),
        "the shell beside the ROOT is found: {shell}"
    );
    assert_eq!(shell["bytes"], serde_json::json!(13), "{shell}");
    // **AND THE VERSION DIRECTORY ITSELF WOULD HAVE SAID NO** — that is the defect, stated as a
    // measurement rather than as a comment.
    let naive = shell_state(&version);
    assert_eq!(
        naive["present"],
        serde_json::json!(false),
        "reading the executable's own directory misses the shell: {naive}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_facts_report_the_update_state() {
    let dir = std::env::temp_dir().join(format!("summrise-facts-{}", std::process::id()));
    let facts = facts(&dir);
    let update = &facts["update"];
    assert!(update.is_object(), "{facts}");
    for generation in ["current", "previous", "pending"] {
        let value = &update[generation];
        assert!(
            value.is_null() || (value["version"].is_string() && value["channel"].is_string()),
            "{facts}"
        );
    }
    let last_swap = &update["last_swap"];
    assert!(
        last_swap.is_null()
            || (last_swap["outcome"].is_string()
                && last_swap["at_ms"].is_u64()
                && last_swap.get("sha256").is_none()),
        "{facts}"
    );
    assert!(update["repairs"].is_array(), "{facts}");
}

#[test]
fn the_facts_are_a_document_a_console_can_render() {
    let facts = facts(&std::env::temp_dir());
    assert!(facts["os"]["name"].is_string(), "{facts}");
    assert!(facts["os"]["arch"].is_string(), "{facts}");
    assert!(facts["uptime_s"].is_u64(), "{facts}");
    assert!(facts["cpu"]["cores"].is_u64(), "{facts}");
    assert!(facts["memory"]["total_bytes"].is_u64(), "{facts}");
    assert!(facts["disks"].is_array(), "{facts}");
    assert!(facts["sessions"].is_array(), "{facts}");
    // Without a helper in this process, the document says so rather than omitting the key.
    assert_eq!(facts["helper"]["registered"], serde_json::json!(false));
}

#[test]
fn the_facts_report_the_configured_terminal_shell_or_null() {
    let facts = facts(&std::env::temp_dir());
    let slot = facts
        .get("terminal_shell")
        .expect("the terminal_shell slot is always present");
    assert!(
        slot.is_null() || slot.is_string(),
        "terminal_shell is a string or null: {slot}"
    );
    assert_eq!(
        slot.as_str().map(str::to_owned),
        crate::capabilities::terminal::configured_shell(),
        "the fact is the operator's SUMMRISE_TERMINAL_SHELL value, null when unset"
    );
}
