//! The installer's second install is an **upgrade**, not a second migration.
//!
//! `device/installer/summrise.nsi` cannot be run on Linux, so this test holds the two halves the NSIS
//! script owns to the launcher's own seam:
//!
//! 1. the script text: an upgrade is guarded by `current.txt`, runs the launcher's
//!    `--install-version <version-dir> <sidecar> --install ... --data ... --port ...`, and keeps
//!    `--migrate-layout` for the no-pointer branch only;
//! 2. the argv: the exact command the setup would run is tokenized and handed to the launcher's
//!    `parse_config`, so a flag the launcher refuses is a failing test rather than a broken install;
//! 3. the transaction: a migrated tree with `versions/0.3.275` gains a staged `versions/0.3.276`
//!    (the installer's own launcher-signed pair, which `--install-version` now accepts) and the
//!    pointer moves only when the candidate's probe succeeds.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use ed25519_dalek::{Signer, SigningKey};
use summrise_launch::{
    current_pointer, hex_encode, install_version, parse_config, previous_pointer,
    read_current_pointer, read_previous_pointer, save_sidecar, sha256_bytes,
    validate_install_version_with, version_dir, version_exe, version_sidecar, Config, Pointer,
    Sidecar, VersionProbe, VERSION_SIDECAR,
};

/// The installer script, compiled into the test: editing the upgrade call without changing this
/// test is not possible.
const NSI: &str = include_str!("../../installer/summrise.nsi");
/// The shared runtime/helper cleanup included by the installer and the native fixture.
const STOP: &str = include_str!("../../installer/runtime-stop.nsh");
/// The installer workflow: the WebView2 bootstrapper must be gone from CI too.
const INSTALLER_WORKFLOW: &str = include_str!("../../../.github/workflows/installer.yml");

/// The version the test setup is installing, and the one `current.txt` already names.
const NEW_VERSION: &str = "0.3.276";
const OLD_VERSION: &str = "0.3.275";

/// The legal command inside the NSIS script: its argv is separated by spaces and double quotes, and
/// it has no embedded quote.
fn upgrade_command() -> String {
    let line = NSI
        .lines()
        .find(|line| line.contains("--install-version") && line.contains("nsExec::ExecToStack"))
        .expect("the installer has an upgrade command");
    let body = line
        .trim()
        .strip_prefix("nsExec::ExecToStack '")
        .expect("the installer runs the launcher through nsExec")
        .strip_suffix('\'')
        .expect("the nsExec argument is quoted");
    body.to_string()
}

/// Split a Windows command line into argv: double quotes group, spaces outside them separate.
fn tokenize(command: &str) -> Vec<String> {
    let mut argv = Vec::new();
    let mut token = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in command.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                if started {
                    argv.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            character => {
                token.push(character);
                started = true;
            }
        }
    }
    if started {
        argv.push(token);
    }
    argv
}

/// The command with the NSIS variables replaced by what the setup would pass.
///
/// `$R2` is the upgrade probe's data directory: the installer resolves it at runtime to
/// `<install>\data`, or to the legacy ProgramData root while an existing install is still on the
/// old layout. `data` is therefore the probe path for the upgrade command.
fn substitute(command: &str, install: &str, data: &str, legacy: &str) -> String {
    command
        .replace("${DATA_DIR}", data)
        .replace("${LEGACY_DATA_DIR}", legacy)
        .replace("$R2", data)
        .replace("${VERSION}", NEW_VERSION)
        .replace("${PORT}", "7737")
        .replace("$INSTDIR", install)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-installer-upgrade-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create the test root");
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The one signing key this test uses; its public half is the "launcher" key the installer's sidecar
/// carries. The key value is arbitrary: the point is that the version pair verifies against it.
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32])
}

fn sidecar_for(version: &str, bytes: &[u8], key: &SigningKey) -> Sidecar {
    let sha256 = sha256_bytes(bytes);
    let channel = "stable";
    let signature = key.sign(format!("{version}\n{channel}\n{sha256}").as_bytes());
    Sidecar {
        version: version.to_string(),
        channel: channel.to_string(),
        sha256,
        signature: hex_encode(&signature.to_bytes()),
    }
}

struct Probe(Result<(), String>);

impl VersionProbe for Probe {
    fn probe(&self, _config: &Config, _version: &summrise_launch::Version) -> Result<(), String> {
        self.0.clone()
    }
}

fn write_version(install: &Path, version: &str, bytes: &[u8]) {
    fs::create_dir_all(version_dir(install, version)).expect("create the version directory");
    fs::write(version_exe(install, version), bytes).expect("write the version app");
    save_sidecar(
        &version_sidecar(install, version),
        &sidecar_for(version, bytes, &signing_key()),
    )
    .expect("write the version sidecar");
}

#[test]
fn the_setup_calls_the_upgrade_on_a_migrated_install_and_migration_only_once() {
    let executes = |flag: &str| {
        NSI.lines()
            .filter(|line| line.contains("nsExec::ExecToStack") && line.contains(flag))
            .count()
    };
    assert_eq!(
        executes("--install-version"),
        1,
        "the installer calls the upgrade exactly once"
    );
    assert_eq!(
        executes("--migrate-layout"),
        1,
        "the first migration remains the only migration call"
    );

    let guard = NSI
        .find("${If} ${FileExists} \"$INSTDIR\\current.txt\"")
        .expect("the upgrade is guarded by current.txt");
    let upgrade = NSI
        .find("nsExec::ExecToStack '\"$INSTDIR\\summrise-launch-${VERSION}.exe\" --install-version")
        .expect("the installer has an upgrade call");
    let migrate = NSI
        .find("nsExec::ExecToStack '\"$INSTDIR\\summrise-launch.exe\" --migrate-layout")
        .expect("the installer has a migration call");
    // `${If} $R8 != "2"` is the one that opens the no-current.txt branch. The upgrade branch has
    // its own nested `${If}`/`${Else}` pair (the stop proof and the restart), so an unqualified
    // search would stop at an inner one.
    let otherwise = NSI
        .find("\n  ${If} $R8 != \"2\"\n    ; THE ONE-TIME MOVE")
        .expect("the migration is the no-current.txt branch");

    assert!(guard < upgrade, "the upgrade is inside the pointer guard");
    assert!(
        upgrade < otherwise && otherwise < migrate,
        "migration is the no-current.txt branch, not a second step after the upgrade"
    );

    let command = upgrade_command();
    let expected = "--install-version \"$INSTDIR\\versions\\${VERSION}\" \
                    \"$INSTDIR\\versions\\${VERSION}\\summrise-device.json\" \
                    --install \"$INSTDIR\" --data \"$R2\" --port ${PORT}";
    assert!(
        command.contains(expected),
        "the upgrade argv is the launcher's contract: {command}"
    );
    assert!(
        NSI.contains("!define DATA_DIR \"$INSTDIR\\data\""),
        "the durable data root is <install>\\data"
    );
    assert!(
        NSI.contains("!define LEGACY_DATA_DIR \"$APPDATA\\Summrise\""),
        "the legacy ProgramData root is named once as the migration source"
    );
    let probe_setup = NSI
        .find("StrCpy $R2 \"${DATA_DIR}\"")
        .expect("the upgrade probe defaults to <install>\\data");
    let probe_legacy = NSI
        .find("StrCpy $R2 \"${LEGACY_DATA_DIR}\"")
        .expect("the upgrade probe falls back to the legacy root");
    let upgrade_call = NSI
        .find("summrise-launch-${VERSION}.exe\" --install-version")
        .expect("the upgrade call is present");
    assert!(
        probe_setup < probe_legacy && probe_legacy < upgrade_call,
        "the probe data is resolved before the upgrade call: setup {probe_setup}, legacy \
         {probe_legacy}, upgrade {upgrade_call}"
    );
    assert!(
        NSI[probe_setup..upgrade_call].contains("${IfNot} ${FileExists} \"$INSTDIR\\data\\*.*\""),
        "an existing non-empty <install>\\data wins over the legacy root in the probe"
    );
    for staging in [
        "SetOutPath \"$INSTDIR\\versions\\${VERSION}\"",
        "File /oname=summrise-device.exe \"${SOURCE}\\summrise-device.exe\"",
        "File /oname=summrise-device.json \"${SOURCE}\\summrise-device.sidecar.json\"",
    ] {
        assert!(
            NSI.contains(staging),
            "the setup stages its own pair into versions\\<version>: {staging}"
        );
    }

    let failure = &NSI[upgrade..otherwise];
    assert!(
        failure.contains("SetErrorLevel 1"),
        "a failed upgrade must make the installer exit non-zero"
    );
    assert!(
        failure.contains("$1"),
        "the failure message reports the launcher's stderr"
    );
    assert!(
        !NSI.contains("Delete \"$INSTDIR\\current.txt\""),
        "the installer never removes the pointer; the launcher owns it"
    );
}

#[test]
fn the_setup_starts_the_service_after_the_pointer_moves_and_requires_the_new_version() {
    let upgrade = NSI
        .find("nsExec::ExecToStack '\"$INSTDIR\\summrise-launch-${VERSION}.exe\" --install-version")
        .expect("the installer has an upgrade call");
    let otherwise = NSI
        .find("\n  ${If} $R8 != \"2\"\n    ; THE ONE-TIME MOVE")
        .expect("the migration is the no-current.txt branch");
    let branch = &NSI[upgrade..otherwise];

    // The proof comes first: `--install-version` runs before anything running is stopped, and the
    // stop is a call site, not the init path (a failed proof must leave the service serving).
    let stop = branch
        .find("Call StopRuntime")
        .expect("the setup stops what is running only in the section");
    let flat = branch
        .find("File /oname=summrise-launch.exe")
        .expect("the flat launcher is replaced");
    let install_service = branch
        .find("--install-service --replace-baseline")
        .expect("the setup re-registers the service it stopped");
    let started = branch
        .find("service ensure-running: exit $0")
        .expect("the setup starts the service through the ops runner after re-registering it");
    let verified = branch[started..]
        .find("Call EnsureServiceRunning")
        .map(|offset| started + offset)
        .expect("the setup proves the service it started is RUNNING");
    let health = branch
        .find("http wait --url http://127.0.0.1:${PORT}/api/health")
        .expect("the setup polls the health endpoint through the ops runner");
    let version = branch
        .find("--expect-version ${VERSION}")
        .expect("the poll requires the reported version to equal ${VERSION}");
    assert!(
        stop < flat,
        "the service is stopped before its images are replaced"
    );
    assert!(
        install_service < started && started < verified,
        "the service is started and then asked for its state"
    );
    assert!(
        verified < health,
        "the service is proven RUNNING before the device is polled"
    );
    assert!(
        health < version,
        "the health answer is matched against the setup's version"
    );
    assert!(
        branch.contains("StrCpy $R5 30000")
            && branch.contains("StrCpy $R5 10000")
            && branch.contains("--timeout-ms $R5"),
        "the version poll is bounded (30 s upgrade / 10 s first install) and passes its timeout"
    );
    assert!(
        !branch.contains("curl"),
        "the health poll must not invoke curl.exe"
    );

    // A failed stop must put the service back rather than abort with it down.
    let failed_stop = branch
        .find("${If} $R6 == \"0\"")
        .expect("the setup checks whether the service stopped");
    let failed_stop_end = branch[failed_stop..]
        .find("FileClose $6")
        .expect("the failed-stop branch closes the log");
    assert!(
        branch[failed_stop..failed_stop + failed_stop_end].contains("Call EnsureServiceRunning"),
        "a stop the setup cannot prove starts the service again before aborting"
    );

    // A mismatch is reported, not repaired: the pointer and previous.txt stay where the launcher
    // left them, so the operator can still roll back with one write and the old version stays on
    // disk.
    let failure = branch
        .find("health: no ${VERSION} answer on port ${PORT}")
        .expect("a version that never answers is logged");
    assert!(
        version < failure,
        "the failure comes after the poll saw a non-matching answer"
    );
    assert!(
        branch[failure..].contains("SetErrorLevel 1"),
        "a version mismatch makes the setup exit non-zero"
    );
    assert!(
        branch[failure..].contains("$4"),
        "the last health answer is logged with the failure"
    );
    assert!(
        branch[failure..].contains("previous.txt"),
        "the failure names the rollback target the operator still has"
    );
    assert!(
        !branch.contains("Delete \"$INSTDIR\\current.txt\"")
            && !branch.contains("Delete \"$INSTDIR\\previous.txt\""),
        "the installer never removes a pointer; the launcher and the operator own them"
    );
}

#[test]
fn the_installer_argv_is_the_launchers_upgrade_argv() {
    let install = r"C:\Program Files\Summrise";
    let data = r"C:\Program Files\Summrise\data";
    let legacy = r"C:\ProgramData\Summrise";
    let argv = tokenize(&substitute(&upgrade_command(), install, data, legacy));

    assert_eq!(
        argv[0],
        format!(r"{install}\summrise-launch-{NEW_VERSION}.exe"),
        "the setup proves the candidate with the launcher it carries, not the running one"
    );
    assert_eq!(argv[1], "--install-version");
    assert_eq!(
        argv[2],
        format!(r"{install}\versions\{NEW_VERSION}"),
        "the version directory is versions\\<version>"
    );
    assert_eq!(
        argv[3],
        format!(r"{install}\versions\{NEW_VERSION}\{VERSION_SIDECAR}"),
        "the sidecar sits beside the app binary"
    );

    // The tail is exactly the launcher's usual install/data/port parser: a flag the launcher does
    // not own would fail here, before any installer is built.
    let config = parse_config(&argv[4..], Path::new(r"C:\nowhere"), None)
        .expect("the launcher accepts the installer's install/data/port flags");
    assert_eq!(config.install, PathBuf::from(install));
    assert_eq!(config.data, PathBuf::from(data));
    assert_eq!(config.port, 7737);
}

/// The legacy install is migrated into `<install>\data` by the launcher's `--install-service`,
/// the repair task carries the same migration flag, and the legacy root is removed only after the
/// migrated service answers health. The uninstaller keeps `<install>\data` on silent uninstall and
/// asks before deleting it (or any legacy leftover) interactively.
#[test]
fn the_installer_migrates_into_install_data_and_keeps_data_on_silent_uninstall() {
    let install = r"C:\Program Files\Summrise";
    let data = r"C:\Program Files\Summrise\data";
    let legacy = r"C:\ProgramData\Summrise";

    let repair_line = NSI
        .lines()
        .find(|line| line.contains("nsExec::ExecToStack") && line.contains("repair register"))
        .expect("the setup registers the repair task through the ops runner");
    assert!(
        repair_line.contains("--install \"$INSTDIR\"")
            && repair_line.contains("--data \"${DATA_DIR}\"")
            && repair_line.contains("--port ${PORT}")
            && repair_line.contains("--migrate-from \"${LEGACY_DATA_DIR}\"")
            && repair_line.contains("--seed-sidecar \"$INSTDIR\\summrise-device.sidecar.json\""),
        "repair register names the install root, the data root, the port, the migration source and \
         the shipped sidecar: {repair_line}"
    );
    assert!(
        !NSI.contains(r#"FileOpen $9 "$INSTDIR\repair.cmd" w"#)
            && !NSI.contains("FileWrite $9 \"@echo off"),
        "the installer no longer writes repair.cmd; the repair task runs the ops runner"
    );

    let install_service_line = NSI
        .lines()
        .find(|line| line.contains("--install-service --replace-baseline"))
        .expect("the setup installs the service");
    let expected =
        "--install \"$INSTDIR\" --data \"${DATA_DIR}\" --migrate-from \"${LEGACY_DATA_DIR}\"";
    assert!(
        install_service_line.contains(expected),
        "the setup passes the new root and the migration source to the launcher: \
         {install_service_line}"
    );
    let migrate_call_sites = NSI
        .lines()
        .filter(|line| {
            line.contains("--migrate-from")
                && (line.contains("FileWrite $9") || line.contains("nsExec::ExecToStack"))
        })
        .count();
    assert_eq!(
        migrate_call_sites, 2,
        "the setup passes --migrate-from at exactly two call sites: the repair task and the \
         launcher's install-service"
    );

    // The public pointer directory is pinned before the stop: SYSTEM/Administrators full, Users
    // read+execute, inherited ACEs removed, applied to existing files. A failure aborts untouched.
    let pointer_acl = NSI
        .find("pointer-acl: exit $0")
        .expect("the setup pins the public pointer directory ACL");
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup stops the runtime");
    assert!(
        pointer_acl < stop,
        "the pointer ACL is pinned before the service is stopped: acl {pointer_acl}, stop {stop}"
    );
    let acl_command = NSI
        .lines()
        .find(|line| {
            line.contains("acl apply") && line.contains("--path \"$APPDATA\\SummriseHelper\"")
        })
        .expect(
            "the setup applies the helper-pointers ACL profile to the public pointer directory",
        );
    for part in [
        "summrise-ops.exe",
        "--path \"$APPDATA\\SummriseHelper\"",
        "--profile helper-pointers",
    ] {
        assert!(
            acl_command.contains(part),
            "the pointer ACL names {part}: {acl_command}"
        );
    }
    assert!(
        !acl_command.contains("icacls") && !acl_command.contains(" /T"),
        "the pointer ACL goes through the ops profile, not icacls; the profile pins only the \
         directory: {acl_command}"
    );
    let pointer_delete = NSI
        .find("Delete \"$APPDATA\\SummriseHelper\\device.port\"")
        .expect("the installer deletes the stale device pointer after stopping the runtime");
    assert!(
        stop < pointer_delete,
        "the per-boot pointer files are deleted after StopRuntime, not while the old device runs: \
         stop {stop}, delete {pointer_delete}"
    );
    assert!(
        NSI[stop..pointer_delete].contains("Call StopRuntime")
            && NSI[pointer_delete..].contains("Delete \"$APPDATA\\SummriseHelper\\helper.token\""),
        "both per-boot pointer files are recreated from the pinned directory after the stop"
    );

    // The install-service argv is the launcher's contract after NSIS substitution too.
    let install_service_body = install_service_line
        .trim()
        .strip_prefix("nsExec::ExecToStack '")
        .expect("the setup runs install-service through nsExec")
        .strip_suffix('\'')
        .expect("the nsExec argument is quoted");
    let argv = tokenize(&substitute(install_service_body, install, data, legacy));
    assert!(
        argv.windows(2)
            .any(|pair| pair[0] == "--migrate-from" && pair[1] == legacy),
        "the launcher sees --migrate-from <legacy>: {argv:?}"
    );
    let mut config_args = Vec::new();
    let mut index = 2;
    while index < argv.len() {
        match argv[index].as_str() {
            "--install-service" | "--replace-baseline" => index += 1,
            "--migrate-from" | "--seed-sidecar" => {
                assert!(index + 1 < argv.len(), "{} needs a value", argv[index]);
                index += 2;
            }
            _ => {
                config_args.push(argv[index].clone());
                index += 1;
            }
        }
    }
    let config = parse_config(&config_args, Path::new(r"C:\nowhere"), None)
        .expect("the install-service argv's install/data/port subset parses");
    assert_eq!(config.install, PathBuf::from(install));
    assert_eq!(config.data, PathBuf::from(data));
    assert_eq!(config.port, 7737);

    let health = NSI
        .find("health: ok on port ${PORT}")
        .expect("the setup logs the health answer");
    let legacy_removal = NSI
        .find("RMDir /r \"${LEGACY_DATA_DIR}\"")
        .expect("the legacy root is removed after health");
    assert!(
        health < legacy_removal,
        "the legacy root is kept until the migrated service answers health: health {health}, \
         removal {legacy_removal}"
    );
    assert!(
        NSI[health..legacy_removal].contains("ONLY AFTER THE MIGRATED SERVICE IS HEALTHY"),
        "the removal is documented as the post-health cleanup"
    );
    let broker_guard = NSI
        .find("${FileExists} \"${LEGACY_DATA_DIR}\\broker\\*.*\"")
        .expect("the post-health cleanup guards the temporary local broker workaround");
    assert!(
        health < broker_guard && broker_guard < legacy_removal,
        "a legacy broker under ProgramData\\Summrise\\broker keeps its root alive: health {health}, \
         guard {broker_guard}, removal {legacy_removal}"
    );
    assert!(
        NSI[broker_guard..legacy_removal].contains("preserving ${LEGACY_DATA_DIR}")
            && NSI[broker_guard..legacy_removal].contains("local mesh broker workaround"),
        "the preserved legacy root is logged with its reason"
    );

    let uninstall = &NSI[NSI
        .find("Section \"Uninstall\"")
        .expect("uninstaller section")..];
    let silent = uninstall
        .find("${IfNot} ${Silent}")
        .expect("the uninstaller gates data deletion on interactivity");
    let delete_data = uninstall
        .find("RMDir /r \"${DATA_DIR}\"")
        .expect("the interactive uninstall can delete <install>\\data");
    assert!(
        silent < delete_data,
        "silent uninstall keeps <install>\\data; only the interactive branch may remove it"
    );
    assert_eq!(
        uninstall.matches("RMDir /r \"${DATA_DIR}\"").count(),
        1,
        "there is exactly one deletion of <install>\\data, in the interactive branch"
    );
    assert!(
        uninstall.contains("Delete the device data in ${DATA_DIR}?"),
        "the interactive uninstall names the new data root in its prompt"
    );
    assert!(
        uninstall.contains("Delete the legacy device data in ${LEGACY_DATA_DIR}?"),
        "an interactive uninstall can also remove a migration leftover"
    );
    for pointer in [
        r#"Delete "$APPDATA\SummriseHelper\device.port""#,
        r#"Delete "$APPDATA\SummriseHelper\helper.token""#,
    ] {
        assert!(
            uninstall.contains(pointer),
            "uninstall removes the per-boot public pointer: {pointer}"
        );
    }
}

#[test]
fn an_installer_upgrade_stages_a_version_and_moves_the_pointer() {
    let tmp = TempDir::new("moves-pointer");
    let install = tmp.path().join("install");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");
    write_version(&install, OLD_VERSION, b"the running build");
    fs::write(current_pointer(&install), format!("{OLD_VERSION}\n")).expect("the pointer");

    // What the setup does on a migrated layout: stage its own pair as versions/<version>.
    write_version(&install, NEW_VERSION, b"the new setup's app");

    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());
    let pair = validate_install_version_with(
        &version_exe(&install, NEW_VERSION),
        &version_sidecar(&install, NEW_VERSION),
        &[&pubkey],
    )
    .expect("the installer's launcher-signed pair verifies for --install-version");

    let config = Config {
        install: install.clone(),
        data,
        port: 7_737,
    };
    let installed = install_version(&config, NEW_VERSION, &pair, &Probe(Ok(())))
        .expect("a proven upgrade becomes current");

    assert_eq!(installed.version.name, NEW_VERSION);
    assert_eq!(installed.previous.as_deref(), Some(OLD_VERSION));
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version(NEW_VERSION.to_string())
    );
    assert_eq!(
        read_previous_pointer(&install),
        Pointer::Version(OLD_VERSION.to_string()),
        "the version the setup replaced stays as the rollback target"
    );
    assert!(
        version_exe(&install, OLD_VERSION).is_file(),
        "the old version directory is kept for a rollback"
    );
    assert_eq!(
        fs::read(version_exe(&install, NEW_VERSION)).expect("the new app"),
        b"the new setup's app"
    );
}

#[test]
fn a_failed_installer_upgrade_leaves_the_pointer_alone() {
    let tmp = TempDir::new("failed-upgrade");
    let install = tmp.path().join("install");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");
    write_version(&install, OLD_VERSION, b"the running build");
    fs::write(current_pointer(&install), format!("{OLD_VERSION}\n")).expect("the pointer");
    write_version(&install, NEW_VERSION, b"the unproven setup");

    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());
    let pair = validate_install_version_with(
        &version_exe(&install, NEW_VERSION),
        &version_sidecar(&install, NEW_VERSION),
        &[&pubkey],
    )
    .expect("the staged pair verifies");
    let config = Config {
        install: install.clone(),
        data,
        port: 7_737,
    };

    let error = install_version(
        &config,
        NEW_VERSION,
        &pair,
        &Probe(Err("it never answered /api/health".to_string())),
    )
    .expect_err("a candidate that cannot serve is refused");
    assert!(error.contains("health"), "{error}");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version(OLD_VERSION.to_string()),
        "the launcher writes the pointer only after the probe; a failure leaves it untouched"
    );
    assert!(
        !previous_pointer(&install).exists(),
        "a failed probe never records a previous version either"
    );
    assert!(
        version_exe(&install, OLD_VERSION).is_file(),
        "the running version is still on disk"
    );
}

/// The relay function's text, from its `Function` line to its matching `FunctionEnd`.
fn relay_function() -> &'static str {
    let start = NSI
        .find("Function RelaySupervisedSetup")
        .expect("the installer has the supervised hand-off");
    let end = NSI[start..]
        .find("\nFunctionEnd")
        .expect("the relay function ends");
    &NSI[start..start + end]
}

#[test]
fn a_supervised_silent_setup_hands_the_stop_to_a_task_before_the_upgrade_or_stop() {
    let relay = relay_function();

    // The condition is the supervisor's own mark, silent mode, an existing install, and a service
    // there is something to stop. The marker is read from the environment, not guessed from argv:
    // the launcher sets it for the app and `runs.exec` commands inherit it (measured 2026-11-07).
    assert!(
        relay.contains("${IfNot} ${Silent}"),
        "an interactive wizard is not handed off"
    );
    assert!(relay.contains(r#"ReadEnvStr $0 "SUMMRISE_SUPERVISED""#));
    assert!(
        relay.contains(r#"${StrStr} $0 "$CMDLINE" "/RELAYED""#),
        "the relayed run cannot relay again"
    );
    assert!(
        relay.contains(r#"${If} $R8 == "0""#),
        "a first install has no SummriseLaunch to stop"
    );
    assert!(
        relay.contains(r#""$INSTDIR\summrise-ops.exe" service status --name ${SERVICE}"#)
            && relay.contains(r#"$\"state$\":$\"running$\""#),
        "the hand-off is only for a service the stop would take down, read from the runner's JSON"
    );

    // The task runs the same executable with the silent marker as separate argv tokens. The Task
    // Scheduler API stores Path and Arguments apart, so a setup path with a space cannot be split
    // at the first space the way the old schtasks `/tr` string was.
    assert!(relay.contains(
        r#""$INSTDIR\summrise-ops.exe" task register --name ${RELAY_TASK} --exe "$EXEDIR\$EXEFILE" --arg /S --arg /RELAYED --principal system --run-level highest --trigger onstart --replace"#
    ));
    assert!(
        relay.contains("--arg /S --arg /RELAYED"),
        "the relayed arguments are the two literal argv tokens"
    );
    assert!(
        !relay.contains("/CONSOLE=") && !relay.contains("/CODE="),
        "C5e retired installer auto-enrolment: the relay carries no console pair"
    );
    assert!(relay.contains(r#""$INSTDIR\summrise-ops.exe" task start --name ${RELAY_TASK}"#));
    assert!(
        relay.contains(
            r#""$INSTDIR\summrise-ops.exe" task unregister --name ${RELAY_TASK} --if-present"#
        ),
        "a created but unstarted relay is taken back with an absent-safe unregister"
    );
    assert!(
        relay.contains(r#"StrCpy $R3 "-1""#),
        "a task that cannot be created or started is a failure, not a silent continue"
    );

    // The call site: the hand-off is before the staging copy of the carried proving launcher,
    // before its `--install-version` call and before the stop. A relay that ran after any of them
    // would be too late for the process the stop kills. (The early ops extraction and repair
    // registration above the call do not replace a running image: an older repair tick is waited
    // out before the runner is written.)
    let call = NSI
        .find("Call RelaySupervisedSetup")
        .expect("the section calls the relay");
    let staged = NSI
        .find(r#"File /oname=summrise-launch-${VERSION}.exe"#)
        .expect("the setup carries the proving launcher");
    let upgrade = NSI
        .find("nsExec::ExecToStack '\"$INSTDIR\\summrise-launch-${VERSION}.exe\" --install-version")
        .expect("the setup proves the candidate");
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup stops what is running only in the section");
    assert!(
        call < staged && call < upgrade && call < stop,
        "the relay runs before the first write or stop"
    );
    let block_end = NSI[call..]
        .find("${EndIf}")
        .expect("the hand-off branch ends");
    let handoff = &NSI[call..call + block_end];
    assert!(
        handoff.contains(r#"${If} $R3 == "1""#),
        "only the started hand-off exits 3"
    );
    assert!(
        handoff.contains("SetErrorLevel 3") && handoff.contains("Quit"),
        "the supervised setup quits with the hand-off code"
    );
}

#[test]
fn the_relayed_run_appends_its_log_and_deletes_its_task() {
    let start = NSI
        .find("Function .onInit")
        .expect("the installer has an init");
    let end = NSI[start..]
        .find("\nFunctionEnd")
        .expect("the init function ends");
    let init = &NSI[start..start + end];

    // One install, two processes: the first run's header explains the hand-off, and the task's run
    // appends the stop/copy/start. Truncating would erase the reason the first process returned.
    assert!(init.contains(r#"${StrStr} $R3 "$CMDLINE" "/RELAYED""#));
    assert!(init.contains(r#"FileOpen $6 "$TEMP\summrise-setup.log" w"#));
    assert!(init.contains(r#"FileOpen $6 "$TEMP\summrise-setup.log" a"#));
    assert!(
        init.contains("relayed=1"),
        "the log says which process wrote the line"
    );
    assert!(
        init.contains(
            r#""$INSTDIR\summrise-ops.exe" task unregister --name ${RELAY_TASK} --if-present"#
        ),
        "the task is one-shot: a boot-time repeat install is not left registered"
    );
    let seeding = init
        .find("ReadRegStr $R9 HKLM")
        .expect("the existing install root is read");
    let unregister = init
        .find("task unregister --name ${RELAY_TASK} --if-present")
        .expect("the relayed run unregisters its own task");
    let root_check = init
        .find("Call CheckInstallRoot")
        .expect("the root check follows the relay cleanup");
    assert!(
        seeding < unregister && unregister < root_check,
        "the relayed task is taken back after the root is resolved and before the root check: \
         seeding {seeding}, unregister {unregister}, root check {root_check}"
    );
    let guard = init[..unregister]
        .rfind(r#"${If} ${FileExists} "$INSTDIR\summrise-ops.exe""#)
        .expect("the relay cleanup is guarded by the runner's existence");
    assert!(
        guard < unregister,
        "the relay cleanup only runs the runner when it exists (a hand-started /RELAYED run has none)"
    );
    assert!(
        init[unregister..].contains("boot-time repeat install")
            && init[unregister..].contains("SetErrorLevel 1"),
        "a real relay-task delete failure aborts instead of leaving a boot-time repeat install"
    );
}

/// Expand the NSIS escapes and variables the registration lines carry. The install root has a
/// space on purpose: that is the input that broke the registration twice — once unquoted, once
/// over-quoted.
fn expand_registration(line: &str) -> String {
    line.replace("$\\\"", "\"")
        .replace("${RELAY_TASK}", "SummriseSetupRelay")
        .replace("${DATA_DIR}", r"E:\Program Files\Summrise\data")
        .replace("${LEGACY_DATA_DIR}", r"C:\ProgramData\Summrise")
        .replace("${PORT}", "7737")
        .replace(
            "$EXEDIR\\$EXEFILE",
            r"C:\Windows\Temp\SummriseSetup-0.3.999.exe",
        )
        .replace("$INSTDIR", r"E:\Program Files\Summrise")
}

/// Split a Windows command line the way `CommandLineToArgvW` does for the shapes the installer
/// sends: backslashes are literal unless they precede a double quote; `\"` is a literal quote and
/// a bare `"` toggles the quoted state. A path with a space that arrives split at the space fails
/// here for the same reason it failed on the device.
fn windows_argv(command: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut backslashes = 0usize;
    let mut started = false;
    for character in command.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                current.push_str(&"\\".repeat(backslashes / 2));
                if backslashes.is_multiple_of(2) {
                    quoted = !quoted;
                } else {
                    current.push('"');
                }
                backslashes = 0;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                current.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            character => {
                current.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                current.push(character);
                started = true;
            }
        }
    }
    current.push_str(&"\\".repeat(backslashes));
    if started {
        args.push(current);
    }
    args
}

/// The argv of one `nsExec::ExecToStack` task-registration line, with the NSIS variables expanded.
fn registration_argv(line: &str) -> Vec<String> {
    let body = line
        .trim()
        .strip_prefix("nsExec::ExecToStack '")
        .expect("a task registration runs through nsExec::ExecToStack")
        .strip_suffix('\'')
        .expect("the nsExec argument is quoted");
    windows_argv(&expand_registration(body))
}

#[test]
fn every_task_registration_passes_a_path_with_a_space_as_one_argument() {
    // The install root and the setup path both carry spaces on purpose: the old schtasks `/tr`
    // string was split at the first space twice (the unquoted 0.3.279 form and the over-quoted
    // 0.3.289 form). The runner takes argv and the Task Scheduler API stores Path and Arguments
    // separately, so every path must arrive as ONE argv token and every `--arg` value must survive
    // intact.
    let registrations: Vec<&str> = NSI
        .lines()
        .filter(|line| {
            line.contains("nsExec::ExecToStack '")
                && (line.contains(" task register ") || line.contains(" repair register "))
        })
        .collect();
    assert_eq!(
        registrations.len(),
        3,
        "the setup registers the relay, the shell start and the repair task through the ops runner"
    );

    let ops = r"E:\Program Files\Summrise\summrise-ops.exe";
    let install = r"E:\Program Files\Summrise";
    let expected: [(&str, Vec<&str>); 3] = [
        (
            "SummriseRepair",
            vec![
                ops,
                "repair",
                "register",
                "--install",
                install,
                "--data",
                r"E:\Program Files\Summrise\data",
                "--port",
                "7737",
                "--migrate-from",
                r"C:\ProgramData\Summrise",
                "--seed-sidecar",
                r"E:\Program Files\Summrise\summrise-device.sidecar.json",
            ],
        ),
        (
            "SummriseShellStart",
            vec![
                ops,
                "task",
                "register",
                "--name",
                "SummriseShellStart",
                "--exe",
                r"E:\Program Files\Summrise\summrise-launch.exe",
                "--arg",
                "--start-shell",
                "--arg",
                "--install",
                "--arg",
                install,
                "--principal",
                "system",
                "--run-level",
                "highest",
                "--trigger",
                "onstart",
                "--replace",
            ],
        ),
        (
            "SummriseSetupRelay",
            vec![
                ops,
                "task",
                "register",
                "--name",
                "SummriseSetupRelay",
                "--exe",
                r"C:\Windows\Temp\SummriseSetup-0.3.999.exe",
                "--arg",
                "/S",
                "--arg",
                "/RELAYED",
                "--principal",
                "system",
                "--run-level",
                "highest",
                "--trigger",
                "onstart",
                "--replace",
            ],
        ),
    ];

    let mut observed: Vec<(String, Vec<String>)> = Vec::new();
    for line in &registrations {
        assert!(
            !line.contains("schtasks")
                && !line.contains("repair.cmd")
                && !line.contains("start-shell.cmd"),
            "a task registration must not name a Windows utility or a generated script: {line}"
        );
        let argv = registration_argv(line);
        assert_eq!(
            argv.first().map(String::as_str),
            Some(ops),
            "the runner is the quoted executable in the install root: {argv:?}"
        );
        let name = if argv.get(1).map(String::as_str) == Some("repair") {
            "SummriseRepair".to_string()
        } else {
            argv.iter()
                .position(|argument| argument == "--name")
                .and_then(|index| argv.get(index + 1))
                .cloned()
                .expect("a task register line names its task")
        };
        observed.push((name, argv));
    }

    for (name, want) in expected {
        let actual = observed
            .iter()
            .find(|(observed_name, _)| observed_name == name)
            .unwrap_or_else(|| panic!("the setup registers {name}"));
        let want: Vec<String> = want.into_iter().map(str::to_string).collect();
        assert_eq!(
            actual.1, want,
            "the {name} registration argv keeps every path with a space as one token and every \
             --arg value intact"
        );
    }

    // A failed create leaves no task to start; the old code still called `/run` and logged a
    // second, misleading "cannot find the file" instead of surfacing the create line.
    assert!(NSI.contains("shell task not created; the tray waits for the login Run entry"));
    assert!(
        NSI.contains(r#"task unregister --name SummriseShellStart --if-present"#),
        "the one-shot shell task is taken back with an absent-safe unregister"
    );
    assert!(
        NSI.contains(r#"task unregister --name ${RELAY_TASK} --if-present"#),
        "the uninstaller takes a hand-off task back"
    );
}

/// **A SETUP THAT ENDS AT THE STOP HAS ALREADY RE-REGISTERED THE REPAIR TASK.** The 9VH's 0.3.288
/// `/S` log ends at `stop: sc stop: exit 0` — the supervised stop killed the setup before its next
/// line — and the registration that sat after the copy and the stop never ran. The 0.3.279 task
/// (`Command=C:\Program` + `Arguments=Files\Summrise\repair.cmd`, last result 0x80070002) survived
/// two releases because of it. The script and the task now precede the hand-off, the stop and the
/// copy, so no step that can end the setup can leave a repair task that cannot start.
#[test]
fn the_repair_task_is_registered_before_the_steps_that_can_end_the_setup() {
    let runner = NSI
        .find(r#"File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe""#)
        .expect("the setup extracts the ops runner early");
    let create = NSI
        .find("repair register --install")
        .expect("the setup registers the repair task through the ops runner");
    assert!(
        runner < create,
        "the runner exists before the task that runs it"
    );

    // Every step between the old site and the section's start that can abort or kill the setup:
    // the hand-off, the proving launcher's copy and `--install-version` call, the stop, and the
    // flat-image copy that follows it.
    for later in [
        "Call RelaySupervisedSetup",
        r#"File /oname=summrise-launch-${VERSION}.exe"#,
        "Call StopRuntime",
        r#"File /oname=summrise-launch.exe"#,
    ] {
        let position = NSI
            .find(later)
            .unwrap_or_else(|| panic!("the setup has {later}"));
        assert!(
            create < position,
            "the repair task registration must precede `{later}`: a setup that ends there would skip it"
        );
    }

    // The runner is extracted early and copied again in the final payload (with a retry when a
    // firing tick still holds it); the final copy comes after the stop.
    assert_eq!(
        NSI.matches(r#"File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe""#)
            .count(),
        3,
        "the runner is extracted early and written in the final payload (first try + one retry)"
    );
    let payload = NSI
        .rfind(r#"File /oname=summrise-ops.exe "${SOURCE}\summrise-ops.exe""#)
        .expect("the final payload carries the runner");
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup stops what is running only in the section");
    assert!(
        stop < payload,
        "the final runner copy is part of the post-stop payload: stop {stop}, payload {payload}"
    );
    assert!(
        !NSI.contains(r#"FileOpen $9 "$INSTDIR\repair.cmd" w"#)
            && !NSI.contains(r#"FileOpen $9 "$INSTDIR\start-shell.cmd" w"#),
        "no generated cmd shim is written any more"
    );
}

/// **THE INSTALLER SHIPS THE ELECTRON DESKTOP PAYLOAD.** The desktop app is the login/Run/shortcut
/// surface; the flat Rust shell is retired, the helper is its native child, and a stale old
/// `summrise-shell.exe` must be removed on upgrade. Because NSIS cannot run on this host, the
/// script text itself is what the test holds.
#[test]
fn the_installer_ships_the_desktop_payload_with_the_run_value_and_shortcuts() {
    assert!(
        NSI.contains("!ifndef DESKTOP_SOURCE")
            && NSI.contains("!error \"DESKTOP_SOURCE is required"),
        "a build without DESKTOP_SOURCE must fail at compile time, not ship Rust-only"
    );
    assert!(
        NSI.contains(r#"File /r "${DESKTOP_SOURCE}\*""#),
        "the setup copies the Electron payload"
    );
    assert!(
        NSI.contains(r#"desktop\SummriseDesktop.exe"#)
            && NSI.contains(r#"desktop\resources\app.asar"#),
        "the runtime guards prove the executable and app.asar landed"
    );
    let run_line = NSI
        .lines()
        .find(|line| {
            line.contains("WriteRegStr")
                && line.contains(r#"CurrentVersion\Run"#)
                && line.contains(r#""SummriseShell""#)
        })
        .expect("the setup writes the SummriseShell Run value");
    assert!(
        run_line.contains(r#"'"$INSTDIR\desktop\SummriseDesktop.exe"'"#),
        "the Run value targets the Electron surface, zero arguments: {run_line}"
    );
    assert!(
        !run_line.contains("summrise-shell.exe"),
        "the login Run entry must not start the Rust fallback: {run_line}"
    );
    assert!(
        NSI.contains(r#"StrCpy $R0 "$INSTDIR\desktop\SummriseDesktop.exe""#),
        "the shortcut target is the Electron surface"
    );
    assert!(
        NSI.contains("StrCpy $R1 \"\"")
            && NSI.contains(r#"SetOutPath "$INSTDIR\desktop""#)
            && NSI.contains(r#"CreateShortCut "$DESKTOP\Summrise.lnk" "$R0" "$R1""#)
            && NSI.contains(r#"CreateShortCut "$SMPROGRAMS\Summrise.lnk" "$R0" "$R1""#),
        "the shortcuts have zero arguments and the desktop payload as working directory"
    );
}

/// **THE DESKTOP IMAGE IS CLOSED AND PROVEN RELEASED BEFORE THE COPY.** The runtime stop kills the
/// Electron app and the helper, polls both absent, and checks both images; the desktop payload copy
/// happens after `Call StopRuntime`.
#[test]
fn the_desktop_payload_is_stopped_before_its_image_is_replaced() {
    assert!(
        STOP.contains(r#"proc kill --name SummriseDesktop.exe --install "$INSTDIR""#),
        "the runtime stop closes the Electron desktop image through the ops runner"
    );
    assert!(
        STOP.contains(r#"proc wait --name SummriseDesktop.exe --gone --install "$INSTDIR""#),
        "the runtime stop waits for the desktop process to be gone"
    );
    assert!(
        STOP.contains(r#"proc kill --name summrise-helper.exe --install "$INSTDIR""#)
            && STOP.contains(r#"proc wait --name summrise-helper.exe --gone --install "$INSTDIR""#),
        "the runtime stop closes the helper and waits for it to be gone"
    );
    assert!(
        STOP.contains(r#"CheckHelperImage "$INSTDIR\desktop\SummriseDesktop.exe""#),
        "the runtime stop proves the desktop image is released"
    );
    assert!(
        STOP.contains(r#"CheckHelperImage "$INSTDIR\summrise-helper.exe""#),
        "the runtime stop proves the helper image is released"
    );
    assert!(
        STOP.contains("Function ${PREFIX}StopDesktopHelper"),
        "the shared cleanup function is named for the desktop/helper owner"
    );
    assert!(
        STOP.contains("Call StopDesktopHelper"),
        "StopRuntime calls the desktop/helper cleanup"
    );
    assert!(
        NSI.contains("Call un.StopDesktopHelper"),
        "the uninstaller calls the same cleanup"
    );
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup calls the runtime stop");
    let copy = NSI
        .find(r#"File /r "${DESKTOP_SOURCE}\*""#)
        .expect("the setup copies the desktop payload");
    assert!(
        stop < copy,
        "the runtime/desktop stop must precede the desktop payload copy"
    );
}

/// **USERS NEED RX ON EVERY DESKTOP PAYLOAD.** A payload the logged-in user cannot execute is a
/// login with no tray and no window; the ACL runs after the copy, before the runtime guards and Run.
#[test]
fn the_installer_grants_users_execute_on_every_desktop_replacement() {
    let acl = r#"acl apply --path "$INSTDIR\desktop" --profile desktop-read"#;
    let remove = NSI
        .find(r#"RMDir /r "$INSTDIR\desktop""#)
        .expect("the old desktop directory is removed");
    let copy = NSI
        .find(r#"File /r "${DESKTOP_SOURCE}\*""#)
        .expect("the desktop payload is copied");
    let grant = NSI
        .find(acl)
        .expect("Users get RX on the desktop payload through the ops ACL profile");
    let guard = NSI
        .find(r#"${FileExists} "$INSTDIR\desktop\SummriseDesktop.exe""#)
        .expect("the desktop exe landing is guarded");
    let run = NSI
        .find(r#"WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseShell""#)
        .expect("the Run value is written");
    assert!(
        remove < copy && copy < grant,
        "the old tree is removed, the new tree copied, then the ACL applied"
    );
    assert!(
        grant < guard && grant < run,
        "the ACL is granted before the desktop guard/Run value"
    );
    assert!(
        !NSI.contains("icacls"),
        "the desktop ACL goes through the ops profile, not an external icacls.exe"
    );
}

/// **THE LEGACY LOGIN TASK IS A SECOND OWNER.** The old `SummriseDesktop` task (and any old Run
/// value) is removed before the copy; a failed delete aborts, and the hand-off task is untouched.
#[test]
fn the_installer_removes_the_legacy_desktop_autostart_and_keeps_the_handoff_task() {
    assert!(
        NSI.contains(r#"task unregister --name SummriseDesktop --if-present"#),
        "the setup unregisters the old login task with an absent-safe ops call"
    );
    assert!(
        NSI.contains("desktop task: remove failed; refusing to install a second owner"),
        "a real delete failure aborts rather than leaving a second owner (the runner exits non-zero)"
    );
    let unregister = NSI
        .find(r#"task unregister --name SummriseDesktop --if-present"#)
        .expect("the legacy desktop task is unregistered");
    let abort = NSI[unregister..]
        .find("Abort")
        .map(|offset| unregister + offset)
        .expect("a failed legacy-task delete aborts the install");
    assert!(
        abort > unregister,
        "the delete failure branch aborts after the unregister call"
    );
    assert!(
        NSI.contains(r#"DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseDesktop""#),
        "the old Run value name is removed"
    );
    assert!(
        NSI.contains(r#"task register --name SummriseShellStart"#),
        "the one-shot hand-off task is still created through the ops runner"
    );
    assert!(
        NSI.contains("SummriseShellOnReconnect"),
        "the reconnect-task cleanup is retained"
    );
    assert!(
        NSI.contains(r#"task unregister --name SummriseShellOnReconnect --if-present"#),
        "the reconnect task is removed with an absent-safe unregister"
    );
    assert!(
        NSI.contains("reconnect task: remove failed; refusing to install a second owner"),
        "a real reconnect-task delete failure aborts rather than leaving a second owner"
    );
    let reconnect = NSI
        .find(r#"task unregister --name SummriseShellOnReconnect --if-present"#)
        .expect("the reconnect task is unregistered");
    let reconnect_abort = NSI[reconnect..]
        .find("Abort")
        .map(|offset| reconnect + offset)
        .expect("a failed reconnect-task delete aborts the install");
    assert!(reconnect_abort > reconnect);
}

/// **NO WEBVIEW2 BOOTSTRAPPER OR REQUIREMENT.** Electron carries its own Chromium; the setup
/// records the machine's WebView2 state informationally (and remembers the old fallback's runtime)
/// instead of bundling or requiring an installer. The surface is the Electron desktop payload.
#[test]
fn the_installer_does_not_bundle_the_webview2_bootstrapper() {
    for forbidden in ["WEBVIEW2_SOURCE", "MicrosoftEdgeWebview2Setup.exe"] {
        assert!(
            !NSI.contains(forbidden),
            "the installer script must not reference {forbidden}"
        );
        assert!(
            !INSTALLER_WORKFLOW.contains(forbidden),
            "the installer workflow must not fetch/reference {forbidden}"
        );
    }
    assert!(
        NSI.contains(r#"WOW6432Node\Microsoft\EdgeUpdate\Clients"#),
        "the setup still records the WebView2 runtime state informationally"
    );
    assert!(
        NSI.contains("webview2 runtime:"),
        "the setup still logs the WebView2 state"
    );
    assert!(
        NSI.contains("Electron") && NSI.contains("desktop shell"),
        "the installer names the Electron/desktop shell surface"
    );
}

/// **THE HELPER SHIPS; THE RUST SHELL DOES NOT — BUT A STALE COPY IS CLEANED.** P2 removes the
/// `summrise-shell.exe` payload and its presence guard/log, copies `summrise-helper.exe`, keeps the
/// `--start-shell` hand-off, and defensively deletes a stale `summrise-shell.exe` on install and
/// uninstall so an upgrade from a pre-P2 install leaves no old shell image (nor a second tray).
#[test]
fn the_installer_ships_the_helper_and_cleans_up_a_stale_rust_shell() {
    assert!(
        !NSI.contains("File /oname=summrise-shell.exe"),
        "the installer must not package the retired Rust shell"
    );
    assert!(
        !NSI.contains(r#"${FileExists} "$INSTDIR\summrise-shell.exe""#),
        "the installer must not guard the retired Rust shell's presence"
    );
    assert!(
        !NSI.contains("shell: summrise-shell.exe"),
        "the installer must not log a Rust shell payload"
    );
    assert!(NSI.contains("File /oname=summrise-helper.exe"));
    assert!(NSI.contains(r#"${FileExists} "$INSTDIR\summrise-helper.exe""#));
    assert!(
        NSI.contains(r#"--arg --start-shell --arg --install --arg "$INSTDIR""#),
        "the one-shot start task passes --start-shell --install <root> as launcher argv"
    );
    assert!(
        STOP.contains(r#"proc kill --name summrise-helper.exe --install "$INSTDIR""#),
        "the runtime stop retains helper cleanup"
    );
    assert!(
        STOP.contains(r#"proc kill --name summrise-shell.exe --install "$INSTDIR""#),
        "the runtime stop still kills a stale old Rust shell from an upgraded install"
    );
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup calls the runtime stop");
    let stale_delete = NSI
        .find(r#"Delete "$INSTDIR\summrise-shell.exe""#)
        .expect("the setup deletes a stale pre-P2 Rust shell image");
    assert!(
        stale_delete > stop,
        "the stale Rust shell image is deleted after its running process is stopped"
    );
    let uninstall = &NSI[NSI
        .find("Section \"Uninstall\"")
        .expect("uninstaller section")..];
    assert!(
        uninstall.contains(r#"Delete "$INSTDIR\summrise-shell.exe""#),
        "the uninstaller keeps the defensive delete of a stale Rust shell image"
    );
    for retired in ["--panel", "Open panel", "fallback shell"] {
        assert!(
            !NSI.contains(retired),
            "the installer must not mention the retired Rust shell surface: {retired}"
        );
    }
}

/// **THE ONE-SHOT TASK IS DELETED ON EVERY PATH.** A failed create/run must not leave an onstart
/// task that starts a second surface at the next boot; uninstall removes it too.
#[test]
fn the_one_shot_start_task_is_deleted_on_every_path_and_on_uninstall() {
    let run = NSI
        .find("task start --name SummriseShellStart")
        .expect("the setup runs the one-shot task");
    let after_run = &NSI[run..];
    let branch_end = after_run.find("${EndIf}").expect("the run branch ends");
    let delete = after_run
        .find(r#"task unregister --name SummriseShellStart --if-present"#)
        .expect("the one-shot task is deleted");
    assert!(
        delete > branch_end,
        "the delete must be outside the start success branch, on every path"
    );
    let uninstall = &NSI[NSI
        .find("Section \"Uninstall\"")
        .expect("uninstaller section")..];
    assert!(
        uninstall.contains(r#"task unregister --name SummriseShellStart --if-present"#),
        "the uninstaller removes the one-shot task"
    );
    assert!(
        uninstall.contains(r#"Delete "$INSTDIR\start-shell.cmd""#),
        "the uninstaller still removes an old tree's hand-off script"
    );
    assert!(
        NSI.contains(r#"--arg --start-shell --arg --install --arg "$INSTDIR""#),
        "the launcher runs --start-shell --install <root> directly, with no script wrapper"
    );
    assert!(
        !NSI.contains(r#"FileOpen $9 "$INSTDIR\start-shell.cmd" w"#),
        "the installer never writes start-shell.cmd"
    );
}

/// **UNINSTALL CLEARS THE DESKTOP ARTIFACTS AND RUN VALUES.** Payload, shortcuts, both Run value
/// names and every task (Repair, relay, start, reconnect, legacy desktop) are removed; the data
/// directory's default is preserved.
#[test]
fn the_installer_uninstall_clears_desktop_artifacts_and_run_values() {
    let uninstall = &NSI[NSI
        .find("Section \"Uninstall\"")
        .expect("uninstaller section")..];
    assert!(uninstall.contains(
        r#"DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseShell""#
    ));
    assert!(uninstall.contains(
        r#"DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "SummriseDesktop""#
    ));
    assert!(uninstall.contains(r#"RMDir /r "$INSTDIR\desktop""#));
    for task in [
        r#"task unregister --name SummriseRepair --if-present"#,
        r#"task unregister --name ${RELAY_TASK} --if-present"#,
        r#"task unregister --name SummriseShellStart --if-present"#,
        r#"task unregister --name SummriseShellOnReconnect --if-present"#,
        r#"task unregister --name SummriseDesktop --if-present"#,
    ] {
        assert!(
            uninstall.contains(task),
            "uninstall removes the task with an absent-safe ops call: {task}"
        );
    }
    assert!(
        uninstall.contains("Call un.StopDesktopHelper"),
        "the uninstaller stops the desktop/helper owner before deleting payloads"
    );
    assert!(
        uninstall.contains(r#"proc kill --name summrise-shell.exe --install "$INSTDIR""#),
        "uninstall kills a stale old Rust tray from an upgraded install"
    );
    assert!(
        uninstall.contains(r#"Delete "$INSTDIR\summrise-shell.exe""#),
        "uninstall removes a stale old Rust shell image"
    );
    assert!(
        uninstall.contains(r#"Delete "$INSTDIR\summrise-ops.exe""#),
        "uninstall removes the ops runner"
    );
}

/// The seven tasks the 2.0.10 install found Ready with one past trigger, pointing into the retired
/// `C:\SummriseInstall` tree. The installer never created them; it owns task registration now, so it
/// owns their removal too.
const DORMANT_SETUP_TASKS: [&str; 7] = [
    "SummriseSetup048",
    "SummriseSetup049",
    "SummriseSetup050",
    "SummriseSetup051",
    "SummriseSetup052",
    "SummriseSetup053",
    "SummriseInstallOnce",
];

/// The text of a `Function` block, from its `Function` line to its matching `FunctionEnd`. The
/// uninstaller's copy is named `un.<name>`: `Function un.RemoveDormantSetupTasks` does not contain
/// `Function RemoveDormantSetupTasks`.
fn function_text(name: &str) -> &'static str {
    let start = NSI
        .find(&format!("Function {name}"))
        .unwrap_or_else(|| panic!("the installer has Function {name}"));
    let end = NSI[start..]
        .find("\nFunctionEnd")
        .expect("the function ends");
    &NSI[start..start + end]
}

#[test]
fn the_seven_dormant_setup_tasks_are_removed_on_install_and_uninstall() {
    let install = function_text("RemoveDormantSetupTasks");
    let uninstall = function_text("un.RemoveDormantSetupTasks");

    // The exact names, in both sweeps: a name that is added or dropped is a different defect.
    for name in DORMANT_SETUP_TASKS {
        assert!(install.contains(name), "the install cleanup names {name}");
        assert!(
            uninstall.contains(name),
            "the uninstall cleanup names {name}"
        );
    }
    assert!(
        install.contains("${RELAY_TASK}"),
        "a stale hand-off one-shot is swept by the same install cleanup"
    );
    // NSIS rejects a non-`un.` function call from the uninstall section: the uninstaller's copy
    // of the `"removed":true` parse must use the `UnStrStr` variant, not `${StrStr}`.
    let uninstall_one = function_text("un.RemoveOneDormantSetupTask");
    assert!(
        uninstall_one.contains("${UnStrStr}") && !uninstall_one.contains("${StrStr}"),
        "the uninstaller parses the runner's removed flag with its own StrStr variant"
    );

    // One call site, after the hand-off has already exited on a relayed run and before the first
    // image replacement or stop.
    assert_eq!(
        NSI.matches("Call RemoveDormantSetupTasks").count(),
        1,
        "the install cleanup is called once"
    );
    let call = NSI
        .find("Call RemoveDormantSetupTasks")
        .expect("the section calls the cleanup");
    let relay = NSI
        .find("Call RelaySupervisedSetup")
        .expect("the section calls the hand-off");
    let stop = NSI
        .find("Call StopRuntime")
        .expect("the setup stops what is running only in the section");
    assert!(
        relay < call && call < stop,
        "the cleanup runs after the relay and before the stop: relay {relay}, cleanup {call}, stop {stop}"
    );
    // The hand-off branch is a `Quit` on a relayed run: the sweep must sit after its `${EndIf}`, or
    // the relayed process would delete task state before it leaves. A call next to the `Quit` is
    // still "after the relay" and "before the stop", so the coarse bounds alone do not hold this.
    let branch = NSI
        .find(r#"${If} $R3 == "1""#)
        .expect("the relay exit branch is in the section");
    let branch_end = NSI[branch..]
        .find("${EndIf}")
        .map(|offset| branch + offset)
        .expect("the relay exit branch ends");
    assert!(
        call > branch_end,
        "the sweep runs after the relayed run's Quit branch: branch end {branch_end}, cleanup {call}"
    );
    // And before the reconnect block: that block aborts on a refused delete, and the sweep must
    // precede it (and therefore `Call StopRuntime`) so no image is touched first.
    let reconnect = NSI
        .find(r#"task unregister --name SummriseShellOnReconnect --if-present"#)
        .expect("the reconnect block unregisters its task with an absent-safe ops call");
    assert!(
        call < reconnect,
        "the sweep runs before the reconnect block: cleanup {call}, reconnect {reconnect}"
    );

    // The uninstaller's call, inside `Section "Uninstall"`, with its own log handle around it.
    assert_eq!(
        NSI.matches("Call un.RemoveDormantSetupTasks").count(),
        1,
        "the uninstall cleanup is called once"
    );
    let section = NSI
        .find("Section \"Uninstall\"")
        .expect("the installer has an uninstall section");
    let uninstall_call = NSI
        .find("Call un.RemoveDormantSetupTasks")
        .expect("the uninstall section calls the cleanup");
    assert!(
        uninstall_call > section,
        "the uninstall cleanup is inside the uninstall section"
    );
    let uninstall_end = NSI[section..]
        .find("\nSectionEnd")
        .map(|offset| section + offset)
        .expect("the uninstall section ends");
    assert!(uninstall_call < uninstall_end);
    let open = NSI
        .find("FileOpen $9 \"$TEMP\\summrise-uninstall.log\" w")
        .expect("the uninstaller opens its log");
    assert!(
        section < open && open < uninstall_call,
        "the uninstall log is open before the cleanup writes: open {open}, cleanup {uninstall_call}"
    );
    let close = NSI[uninstall_call..]
        .find("FileClose $9")
        .map(|offset| uninstall_call + offset)
        .expect("the uninstaller closes its log");
    assert!(
        close < uninstall_end,
        "the log is closed before the uninstall section ends: close {close}, end {uninstall_end}"
    );
}

#[test]
fn the_cleanup_never_recreates_a_dormant_task_and_cannot_abort_the_install() {
    let install = function_text("RemoveDormantSetupTasks");
    let helper = function_text("RemoveOneDormantSetupTask");

    // Cleanup is removal: no line of the script registers or repairs one of these tasks again.
    for line in NSI.lines().filter(|line| {
        line.contains("nsExec::ExecToStack '")
            && (line.contains(" task register ") || line.contains(" repair register "))
    }) {
        for name in DORMANT_SETUP_TASKS {
            assert!(
                !line.contains(name),
                "the installer never creates {name}: {line}"
            );
        }
    }

    // `--if-present` keeps an absent task out of the error path, and the runner's JSON says
    // whether it removed one; a real delete failure is non-zero and logged, never fatal.
    let unregister = helper
        .find(r#"task unregister --name "$R9" --if-present"#)
        .expect("the helper unregisters the exact name with an absent-safe ops call");
    let gate = helper[unregister..]
        .find(r#"${If} $0 == "0""#)
        .map(|offset| unregister + offset)
        .expect("the helper distinguishes removed from absent only on a zero exit");
    let removed = helper[gate..]
        .find(r#"$\"removed$\":true"#)
        .map(|offset| gate + offset)
        .expect("the helper reads the runner's removed flag instead of assuming an absent task");
    assert!(
        unregister < gate && gate < removed,
        "the runner's JSON is inspected only after exit 0: unregister {unregister}, gate {gate}, \
         removed check {removed}"
    );
    assert!(
        !helper.contains("schtasks"),
        "the dormant-task cleanup no longer invokes schtasks"
    );

    // One refused or absent task is logged, never fatal: debris must not fail an install.
    for (label, block) in [
        ("the install wrapper", install),
        ("the one-task helper", helper),
    ] {
        assert!(
            !block.contains("Abort"),
            "{label} cannot abort the install over a dormant task"
        );
        assert!(
            !block.contains("SetErrorLevel"),
            "{label} cannot fail the install over a dormant task"
        );
    }

    // The retired tree is named by no line, including any deletion: only the task names point at it.
    assert!(
        !NSI.contains(r"C:\SummriseInstall"),
        "the installer must not write or delete into the retired tree"
    );

    // Reused from the pointer tests: this cleanup deletes tasks, never a version pointer.
    assert!(
        !NSI.contains("Delete \"$INSTDIR\\current.txt\""),
        "the installer never removes the pointer; the launcher owns it"
    );
}

/// Strip an NSIS line's comment: `;` outside a single-, double- or back-quoted string starts a
/// comment. A semicolon inside a string is data (several setup log lines carry one), not a comment.
fn code_of(line: &str) -> &str {
    let mut quote: Option<char> = None;
    for (index, character) in line.char_indices() {
        match character {
            '"' | '\'' | '`' if quote == Some(character) => quote = None,
            '"' | '\'' | '`' if quote.is_none() => quote = Some(character),
            ';' if quote.is_none() => return &line[..index],
            _ => {}
        }
    }
    line
}

/// **THE INSTALLER AND THE SHARED STOP HELPER INVOKE NO WINDOWS COMMAND UTILITY.** The v2.2.16
/// runtime is native: `summrise-ops.exe` owns service, task, ACL, process and HTTP operations, so
/// no `schtasks`, `sc.exe`, `cmd`, `findstr`, `icacls`, `curl.exe`, `tasklist`, `taskkill`,
/// `powershell.exe` or `pwsh.exe` may appear in executable script lines. History comments may
/// still name the retired commands; only code is checked. `nsExec` stays for our own binaries
/// (the launcher and the ops runner), and the helper/desktop image-release proof stays a compiled
/// kernel32 check.
#[test]
fn the_installer_never_invokes_a_windows_command_utility() {
    let banned = [
        "schtasks",
        "sc.exe",
        "cmd /c",
        "cmd.exe",
        "findstr",
        "icacls",
        "curl",
        "tasklist",
        "taskkill",
        "powershell",
        "pwsh",
    ];
    for (label, source) in [("summrise.nsi", NSI), ("runtime-stop.nsh", STOP)] {
        for (number, line) in source.lines().enumerate() {
            let code = code_of(line).to_ascii_lowercase();
            for token in banned {
                assert!(
                    !code.contains(token),
                    "{label}:{} runs the retired Windows utility {token}: {line}",
                    number + 1
                );
            }
        }
    }

    // The retired generated runners (`repair.cmd`, `start-shell.cmd`) are neither written nor
    // referenced by any task. They may only be deleted from an old tree, or named in a log line
    // that says those old files are kept/removed.
    for (label, source) in [("summrise.nsi", NSI), ("runtime-stop.nsh", STOP)] {
        for (number, line) in source.lines().enumerate() {
            let code = code_of(line);
            let trimmed = line.trim_start();
            if trimmed.starts_with("Delete ") || trimmed.starts_with("FileWrite ") {
                continue;
            }
            for name in ["repair.cmd", "start-shell.cmd"] {
                assert!(
                    !code.contains(name),
                    "{label}:{} still uses the retired generated script {name}: {line}",
                    number + 1
                );
            }
        }
    }

    // Every runtime operation goes through the bundled runner at the install root; the image
    // release proof and the own-binary invocations are unchanged.
    assert!(
        NSI.contains(r#""$INSTDIR\summrise-ops.exe""#)
            && STOP.contains(r#""$INSTDIR\summrise-ops.exe""#),
        "the installer and the stop helper call the installed ops runner"
    );
    assert!(
        STOP.contains("nsExec::ExecToStack '${COMMAND}'") && STOP.contains("kernel32::CreateFileW"),
        "own-binary nsExec and the compiled image-release check are kept"
    );
    assert!(
        !NSI.contains("FileOpen $9 \"$INSTDIR\\repair.cmd\"")
            && !NSI.contains("FileOpen $9 \"$INSTDIR\\start-shell.cmd\""),
        "no generated .cmd runner is written"
    );

    // The retired shell, the generated scripts and the migration-only bootstrap are never
    // bundled: NSIS ships only the launcher, device, helper, ops runner and Electron payload.
    for not_shipped in [
        "File /oname=summrise-shell.exe",
        "File /oname=summrise-ops-bootstrap.exe",
        "File /oname=repair.cmd",
        "File /oname=start-shell.cmd",
    ] {
        assert!(
            !NSI.contains(not_shipped),
            "the installer does not bundle {not_shipped}"
        );
    }
    assert!(
        !NSI.contains("summrise-ops-bootstrap") && !STOP.contains("summrise-ops-bootstrap"),
        "the bootstrap helper is migration-only and never bundled by NSIS"
    );
}

/// The finish page of a fresh interactive install must name the supported next step, so a user
/// who just installed Summrise lands on the local-first onboarding instead of hunting for a
/// retired hub entry or tray row. The local page opens on this machine; its first-run choices
/// are Use this machine only / Create a group / Join a group; an admin adds another machine from
/// Add machine. ASCII only (R30: no Unicode arrow).
#[test]
fn the_finish_page_names_the_local_first_onboarding_next_steps() {
    let finish = NSI
        .lines()
        .find(|line| line.contains("!define MUI_FINISHPAGE_TEXT"))
        .expect("the installer defines a finish page text");

    // The local page opens directly; the tray's Open Summrise row reopens the window.
    assert!(
        finish.contains("Summrise opens on this machine's local page"),
        "the finish page must say the local page opens: {finish}"
    );
    assert!(
        finish.contains("Open Summrise") && finish.contains("tray"),
        "the finish page must name the tray row that reopens the window: {finish}"
    );
    for choice in ["Use this machine only", "Create a group", "Join a group"] {
        assert!(
            finish.contains(choice),
            "the finish page must name the onboarding choice {choice:?}: {finish}"
        );
    }

    // Adding another machine: the group admin opens Add machine for a join address and one-time
    // code; the new machine chooses Join a group.
    assert!(
        finish.contains("Add machine") && finish.contains("Join a group"),
        "the finish page must name the add-machine route: {finish}"
    );

    // Retired routes stay out: no hub entry, no public console URL, no old tray/local-page row.
    for retired in [
        "hub entry",
        "console.saisi.online",
        "Machines -> Add a machine",
        "Open local page (this machine)",
        "Enroll this machine",
    ] {
        assert!(
            !finish.contains(retired),
            "the finish page must not name the retired route {retired:?}: {finish}"
        );
    }

    assert!(
        finish.is_ascii(),
        "the finish page text must stay ASCII (R30: no Unicode arrow)"
    );
}
