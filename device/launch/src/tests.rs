#[test]
fn a_port_held_by_a_listener_is_not_bindable_until_it_is_released() {
    let held = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a listener");
    let port = held.local_addr().expect("address").port();
    assert!(
        wait_for_bindable_port(port, Duration::from_millis(300)).is_err(),
        "a held port must not read as bindable"
    );
    drop(held);
    assert!(
        wait_for_bindable_port(port, Duration::from_secs(5)).is_ok(),
        "a released port must read as bindable"
    );
}

use super::*;

#[test]
fn a_give_up_looks_like_a_failure_to_the_scm() {
    assert_eq!(
        failure_code(None),
        1,
        "a signal has no code: report a failure"
    );
    assert_eq!(
        failure_code(Some(0)),
        1,
        "zero on give-up is not a clean stop"
    );
    assert_eq!(failure_code(Some(7)), 7, "a real exit code is kept");
    assert_eq!(
        failure_code(Some(-1073741819)),
        1,
        "0xC0000005 as a signed int must not become 0"
    );
}

#[test]
fn the_child_job_kills_the_app_but_not_the_processes_it_started() {
    // The two Win32 bits are named in CHILD_JOB_LIMITS' doc; assert the exact pair, because
    // dropping either one changes the lifecycle in opposite directions: without the first a
    // dead supervisor orphans the app, without the second stopping the service kills the
    // installer that is replacing it.
    assert_eq!(
        CHILD_JOB_LIMITS & 0x2000,
        0x2000,
        "KILL_ON_JOB_CLOSE keeps a dead supervisor's app from surviving"
    );
    assert_eq!(
        CHILD_JOB_LIMITS & 0x1000,
        0x1000,
        "SILENT_BREAKAWAY_OK keeps the app's children (the installer) out of the job"
    );
    assert_eq!(
        CHILD_JOB_LIMITS & !0x3000,
        0,
        "the supervisor's job asks for no other limit"
    );
}

#[test]
fn the_image_check_is_a_path_not_a_name() {
    let install = Path::new(r"C:\Summrise\summrise-device.exe");
    assert!(same_image(install, install), "the same path matches");
    assert!(same_image(
        install,
        Path::new(r"c:\summrise\SUMMRISE-DEVICE.EXE")
    ));
    assert!(same_image(
        Path::new(r"\\?\C:\Summrise\summrise-device.exe"),
        install
    ));
    assert!(
        !same_image(Path::new(r"D:\Summrise\summrise-device.exe"), install),
        "a second install with the same name is not ours"
    );
}
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;
use std::cell::RefCell;
use std::fs;
use std::net::TcpListener;

#[test]
fn a_transient_replace_error_is_retried_until_the_teardown_passes() {
    let mut calls = 0u32;
    let value = retry_transient(
        || {
            calls += 1;
            if calls < 3 {
                Err(io::Error::from_raw_os_error(32))
            } else {
                Ok(calls)
            }
        },
        |_| true,
        5,
    )
    .expect("the third attempt succeeds");
    assert_eq!(value, 3, "the operation runs until it succeeds");
    assert_eq!(calls, 3);
}

#[test]
fn a_permanent_error_is_not_retried() {
    let mut calls = 0u32;
    let error = retry_transient(
        || -> io::Result<()> {
            calls += 1;
            Err(io::Error::from_raw_os_error(32))
        },
        |_| false,
        5,
    )
    .expect_err("a non-transient error is returned");
    assert_eq!(calls, 1, "one attempt, not five");
    assert_eq!(error.raw_os_error(), Some(32));
}

#[test]
fn the_retry_budget_is_finite() {
    let mut calls = 0u32;
    let _ = retry_transient(
        || -> io::Result<()> {
            calls += 1;
            Err(io::Error::from_raw_os_error(5))
        },
        |_| true,
        3,
    )
    .expect_err("the budget runs out");
    assert_eq!(calls, 4, "the first attempt plus three retries");
}
use std::sync::atomic::{AtomicU32, Ordering};

// A fixed seed stands in for the release signing key. The production constant is still the
// phase-1 placeholder (see LAUNCHER_PUBKEY_HEX); these tests prove the verifier itself.
const TEST_SEED: [u8; 32] = [7u8; 32];
const OTHER_SEED: [u8; 32] = [9u8; 32];

fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&TEST_SEED)
}

fn sidecar_for(version: &str, bytes: &[u8], key: &SigningKey) -> Sidecar {
    let sha256 = sha256_bytes(bytes);
    let channel = "stable";
    let message = format!("{version}\n{channel}\n{sha256}");
    let signature = key.sign(message.as_bytes());
    Sidecar {
        version: version.to_string(),
        channel: channel.to_string(),
        sha256,
        signature: hex_encode(&signature.to_bytes()),
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-launch-{}-{}-{tag}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

fn install_dir(tmp: &TempDir, name: &str) -> PathBuf {
    let install = tmp.path().join(name);
    fs::create_dir_all(&install).expect("create install dir");
    install
}

/// Writes a consistent generation: the binary's bytes and the signed sidecar that describes them.
fn write_generation(
    install: &Path,
    generation: Generation,
    version: &str,
    bytes: &[u8],
) -> Baseline {
    let dir = generation_dir(install, generation.dir_name());
    fs::create_dir_all(&dir).expect("create generation dir");
    fs::write(generation_exe(install, generation.dir_name()), bytes).expect("write generation exe");
    let sidecar = sidecar_for(version, bytes, &signing_key());
    save_sidecar(
        &generation_sidecar(install, generation.dir_name()),
        &sidecar,
    )
    .expect("write generation sidecar");
    Baseline {
        generation,
        exe: generation_exe(install, generation.dir_name()),
        sidecar_path: generation_sidecar(install, generation.dir_name()),
        sidecar,
    }
}

fn assert_needs_human(choice: BaselineChoice, needle: &str) {
    match choice {
        BaselineChoice::NeedsHuman(reason) => assert!(
            reason.contains(needle),
            "the reason should contain {needle:?}: {reason}"
        ),
        other => panic!("expected NeedsHuman({needle:?}), got {other:?}"),
    }
}

#[test]
fn sha256_bytes_matches_the_known_vector() {
    assert_eq!(
        sha256_bytes(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Generation resolution
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn current_wins_when_both_generations_are_consistent() {
    let tmp = TempDir::new("resolve-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");

    let choice = resolve_baseline(&install);
    match &choice {
        BaselineChoice::Current(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.3");
            assert_eq!(baseline.generation, Generation::Current);
        }
        other => panic!("expected Current, got {other:?}"),
    }
}

#[test]
fn previous_is_used_when_current_is_missing() {
    let tmp = TempDir::new("resolve-missing");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");

    let choice = resolve_baseline(&install);
    match &choice {
        BaselineChoice::Previous(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.2");
            assert_eq!(baseline.generation, Generation::Previous);
        }
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn previous_is_used_when_current_pair_disagrees() {
    let tmp = TempDir::new("resolve-inconsistent");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    // A current sidecar that describes bytes the binary does not contain.
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(
        generation_exe(&install, CURRENT_DIR),
        b"tampered current bytes",
    )
    .unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.2");
        }
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn a_zero_length_current_binary_falls_back_to_previous() {
    let tmp = TempDir::new("resolve-empty");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"").unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => assert_eq!(baseline.sidecar.version, "2.0.2"),
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn pending_is_never_selected_as_a_baseline() {
    let tmp = TempDir::new("resolve-pending");
    let install = install_dir(&tmp, "install");
    // `pending` is perfectly consistent, and still must not be booted: nothing probed it.
    write_generation(&install, Generation::Pending, "2.0.4", b"pending bytes");

    assert_needs_human(resolve_baseline(&install), "no baseline generation");
}

#[test]
fn pending_does_not_displace_a_consistent_current() {
    let tmp = TempDir::new("resolve-pending-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    write_generation(&install, Generation::Pending, "2.0.4", b"pending bytes");

    match resolve_baseline(&install) {
        BaselineChoice::Current(baseline) => assert_eq!(baseline.sidecar.version, "2.0.3"),
        other => panic!("expected Current, got {other:?}"),
    }
}

#[test]
fn neither_generation_consistent_needs_a_human_and_names_both() {
    let tmp = TempDir::new("resolve-none");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt").unwrap();

    let choice = resolve_baseline(&install);
    match choice {
        BaselineChoice::NeedsHuman(reason) => {
            assert!(reason.contains("current"), "reason: {reason}");
            assert!(reason.contains("previous"), "reason: {reason}");
        }
        other => panic!("expected NeedsHuman, got {other:?}"),
    }
}

#[test]
fn an_unparsable_current_sidecar_falls_back_to_previous() {
    let tmp = TempDir::new("resolve-garbage");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_sidecar(&install, CURRENT_DIR), b"{ not json").unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => assert_eq!(baseline.sidecar.version, "2.0.2"),
        other => panic!("expected Previous, got {other:?}"),
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// The installer's baseline step (NEW-1)
// ─────────────────────────────────────────────────────────────────────────────────────────────

fn test_pubkey_hex() -> String {
    hex_encode(signing_key().verifying_key().as_bytes())
}

#[test]
fn a_complete_current_generation_is_kept_without_reading_the_seed() {
    let tmp = TempDir::new("ensure-kept");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    let sidecar_before = fs::read(generation_sidecar(&install, CURRENT_DIR)).unwrap();

    let outcome = ensure_baseline(
        &install,
        Some(Path::new("/does/not/exist/seed.json")),
        &test_pubkey_hex(),
        false,
    )
    .expect("a complete current generation is the first case");

    assert_eq!(outcome, BaselineInstall::Kept);
    assert_eq!(
        fs::read(generation_sidecar(&install, CURRENT_DIR)).unwrap(),
        sidecar_before,
        "the installer leaves a verified current generation alone"
    );
}

#[test]
fn the_flat_pair_is_migrated_into_current_with_the_generation_names() {
    let tmp = TempDir::new("ensure-migrate");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let outcome = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect("the flat pair migrates without a seed");

    assert_eq!(outcome, BaselineInstall::Migrated);
    match resolve_baseline(&install) {
        BaselineChoice::Current(current) => {
            assert_eq!(current.sidecar.version, "2.0.3");
            assert_eq!(
                current.sidecar_path,
                generation_sidecar(&install, CURRENT_DIR),
                "the flat sidecar was renamed to baseline.json"
            );
            assert_eq!(fs::read(&current.exe).unwrap(), b"flat bytes");
        }
        other => panic!("expected a migrated Current generation, got {other:?}"),
    }
    assert!(
        flat_exe(&install).is_file(),
        "migration copies; it does not delete the old pair"
    );
}

/// A migration is a seed by another name: the launcher key must have signed the pair, or the
/// "first generation" would be whichever sidecar sat beside the install.
#[test]
fn a_flat_pair_signed_by_another_key_is_not_migrated() {
    let tmp = TempDir::new("ensure-migrate-foreign");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let other = SigningKey::from_bytes(&[0x77; 32]);
    let other_hex = other
        .verifying_key()
        .as_bytes()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            hex.push_str(&format!("{byte:02x}"));
            hex
        });
    let error = ensure_baseline(&install, None, &other_hex, false)
        .expect_err("a foreign signature must not become the first generation");
    assert!(
        error.contains("cannot migrate the pre-generation baseline"),
        "the refusal names the step and the key: {error}"
    );
    assert!(
        !generation_dir(&install, CURRENT_DIR).exists(),
        "nothing was promoted"
    );
}

/// The supervisor boots a generation only when its sidecar verifies against the launcher key.
#[test]
fn a_generation_must_verify_before_it_can_boot() {
    let tmp = TempDir::new("resolve-signed");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"flat bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();
    ensure_baseline(&install, None, &test_pubkey_hex(), false).expect("the pair is seeded");

    assert!(
        matches!(
            resolve_baseline_signed_with(&install, &[&test_pubkey_hex()]),
            BaselineChoice::Current(_)
        ),
        "the launcher's own signature is bootable"
    );
    let other = SigningKey::from_bytes(&[0x66; 32]);
    let other_hex = other
        .verifying_key()
        .as_bytes()
        .iter()
        .fold(String::new(), |mut hex, byte| {
            hex.push_str(&format!("{byte:02x}"));
            hex
        });
    match resolve_baseline_signed_with(&install, &[&other_hex]) {
        BaselineChoice::NeedsHuman(reason) => assert!(
            reason.contains("not signed by this build"),
            "the refusal says why: {reason}"
        ),
        other => panic!("an unsigned generation must not boot: {other:?}"),
    }
}

/// A COMMITTED UPDATE IS RELEASE-SIGNED, AND IT MUST STILL BOOT. The first version of the boot
/// check only accepted the launcher key, so the generation a successful update promoted was called
/// untrusted at the next start, the old one was restored over it, and two updates in one supervisor
/// lifetime left nothing bootable. Both keys are this build's.
#[test]
fn a_release_signed_generation_boots_like_the_launcher_signed_one() {
    let tmp = TempDir::new("two-key-baseline");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"seed bytes").unwrap();
    let seed = sidecar_for("1.0.0", b"seed bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &seed).unwrap();
    ensure_baseline(&install, None, &test_pubkey_hex(), false).expect("the launcher seeds");

    // The update: a pair signed with the release key, promoted into `baseline/current` exactly as
    // `commit_pending` does after the probe.
    let release_key = SigningKey::from_bytes(&[0x5a; 32]);
    let release_hex =
        release_key
            .verifying_key()
            .as_bytes()
            .iter()
            .fold(String::new(), |mut hex, byte| {
                hex.push_str(&format!("{byte:02x}"));
                hex
            });
    fs::write(app_exe(&install), b"updated bytes").unwrap();
    let updated = sidecar_for("2.0.0", b"updated bytes", &release_key);
    install_generation_pair(&install, &app_exe(&install), &updated)
        .expect("the promoted pair is written");

    let launcher_hex = test_pubkey_hex();
    match resolve_baseline_signed_with(&install, &[&launcher_hex, &release_hex]) {
        BaselineChoice::Current(current) => assert_eq!(current.sidecar.version, "2.0.0"),
        other => panic!("a release-signed generation must boot: {other:?}"),
    }
    // And the bug it pins: the launcher key alone does not accept it.
    assert!(matches!(
        resolve_baseline_signed_with(&install, &[&launcher_hex]),
        BaselineChoice::NeedsHuman(_)
    ));
}

/// The staged sidecar and the swap request are app-writable; the supervisor must not read
/// whatever sits there into memory on every poll.
#[test]
fn an_oversized_sidecar_or_request_is_refused_without_a_full_read() {
    let tmp = TempDir::new("capped-reads");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(&install).unwrap();
    let big = MAX_SIDECAR_BYTES + 1;

    let sidecar_path = install.join("summrise-device.new.json");
    fs::write(&sidecar_path, vec![b' '; big as usize]).unwrap();
    let error = load_sidecar(&sidecar_path).expect_err("a sidecar has a size limit");
    assert!(
        error.contains("the limit is"),
        "the refusal names the bound: {error}"
    );

    let request_path = install.join("swap.request.json");
    fs::write(
        &request_path,
        vec![b' '; (MAX_SWAP_REQUEST_BYTES + 1) as usize],
    )
    .unwrap();
    match read_swap_request(&request_path, 1) {
        SwapRequestState::Invalid(message) => {
            assert!(message.contains("the limit is"), "{message}")
        }
        other => panic!("an oversized request is invalid, not missing: {other:?}"),
    }
}

#[test]
fn a_flat_pair_whose_hash_disagrees_is_refused_not_promoted() {
    let tmp = TempDir::new("ensure-migrate-bad");
    let install = install_dir(&tmp, "install");
    fs::create_dir_all(baseline_dir(&install)).unwrap();
    fs::write(flat_exe(&install), b"flat bytes").unwrap();
    let sidecar = sidecar_for("2.0.3", b"other bytes", &signing_key());
    save_sidecar(&flat_sidecar(&install), &sidecar).unwrap();

    let error = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect_err("a flat pair that does not hash must be refused");

    assert!(error.contains("hashes to"), "error: {error}");
    assert!(
        !generation_dir(&install, CURRENT_DIR).exists(),
        "a refused migration writes no current generation"
    );
}

#[test]
fn a_missing_baseline_is_seeded_from_the_app_and_the_shipped_sidecar() {
    let tmp = TempDir::new("ensure-seed");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();
    let seed = tmp.path().join("seed-baseline.json");
    save_sidecar(
        &seed,
        &sidecar_for("2.0.3", b"downloaded app bytes", &signing_key()),
    )
    .unwrap();

    let outcome = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), false)
        .expect("the signed seed creates the first generation");

    assert_eq!(outcome, BaselineInstall::Seeded);
    match resolve_baseline(&install) {
        BaselineChoice::Current(current) => {
            assert_eq!(current.sidecar.version, "2.0.3");
            assert_eq!(
                current.sidecar.sha256,
                sha256_bytes(b"downloaded app bytes")
            );
            assert_eq!(fs::read(&current.exe).unwrap(), b"downloaded app bytes");
        }
        other => panic!("expected a seeded Current generation, got {other:?}"),
    }
    assert!(app_exe(&install).is_file(), "seeding copies, not moves");
}

/// C1: the seed sidecar has exactly one owner, the launcher key. A sidecar signed with the
/// release key (the key that signs release documents and updates) must be refused, and the
/// refusal must name the key the operator has to sign with — otherwise the error reads as a
/// corrupt signature and the next hour goes into regenerating keys.
#[test]
fn a_seed_signed_by_the_release_key_is_refused_naming_the_launcher_key() {
    let tmp = TempDir::new("ensure-seed-bad-key");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();
    let seed = tmp.path().join("seed-baseline.json");
    let release_key = SigningKey::from_bytes(&OTHER_SEED);
    save_sidecar(
        &seed,
        &sidecar_for("2.0.3", b"downloaded app bytes", &release_key),
    )
    .unwrap();

    let error = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), false)
        .expect_err("a release-key-signed seed must not become the baseline");

    assert!(
        error.contains("launcher key"),
        "the refusal must name the launcher key: {error}"
    );
    assert!(
        error.contains("SUMMRISE_LAUNCHER_PUBKEY"),
        "the refusal must name the build-time variable that owns the seed: {error}"
    );
    assert!(!generation_dir(&install, CURRENT_DIR).exists());
}

#[test]
fn a_tree_with_no_baseline_and_no_seed_is_refused_with_the_flag_to_pass() {
    let tmp = TempDir::new("ensure-nothing");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"downloaded app bytes").unwrap();

    let error = ensure_baseline(&install, None, &test_pubkey_hex(), false)
        .expect_err("without a seed there is no pair to create");

    assert!(error.contains("--seed-sidecar"), "error: {error}");
    assert!(!generation_dir(&install, CURRENT_DIR).exists());
}

#[cfg(unix)]
#[test]
fn a_planted_tmp_link_cannot_redirect_an_atomic_write_or_copy() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new("atomic-link");
    let install = install_dir(&tmp, "install");
    let victim = install.join("victim.txt");
    fs::write(&victim, b"untouched").unwrap();

    // The old writer's fixed name; planting it as a link used to make the write go through it.
    let target = generation_sidecar(&install, CURRENT_DIR);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    symlink(&victim, target.with_file_name("baseline.json.tmp")).unwrap();
    save_sidecar(
        &target,
        &sidecar_for("2.0.3", b"current bytes", &signing_key()),
    )
    .expect("the sidecar write succeeds under a different temp name");
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(load_sidecar(&target).unwrap().version, "2.0.3");

    // The copy half: a planted `<app>.tmp` must not receive the restored binary.
    fs::write(generation_exe(&install, CURRENT_DIR), b"current bytes").unwrap();
    let app = app_exe(&install);
    symlink(&victim, app.with_file_name("summrise-device.exe.tmp")).unwrap();
    let baseline = match resolve_baseline(&install) {
        BaselineChoice::Current(baseline) => baseline,
        other => panic!("expected Current, got {other:?}"),
    };
    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(&victim).unwrap(), b"untouched");
    assert_eq!(fs::read(&app).unwrap(), b"current bytes");
}

#[test]
fn restore_previous_into_current_restores_the_whole_pair() {
    let tmp = TempDir::new("restore-previous");
    let install = install_dir(&tmp, "install");
    let previous = write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt").unwrap();

    let restored = restore_previous_into_current(&install).expect("restore");
    assert_eq!(restored.generation, Generation::Current);
    assert_eq!(restored.sidecar.version, "2.0.2");
    assert_eq!(
        fs::read(generation_exe(&install, CURRENT_DIR)).unwrap(),
        b"previous bytes",
        "the binary came from previous"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.2",
        "the sidecar came from previous, so the pair agrees"
    );
    assert!(
        generation_dir(&install, PREVIOUS_DIR).is_dir(),
        "the fallback generation is kept, not consumed"
    );
    assert_eq!(previous.sidecar.sha256, restored.sidecar.sha256);
}

#[test]
fn restore_previous_refuses_an_inconsistent_previous() {
    let tmp = TempDir::new("restore-previous-bad");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    fs::write(generation_exe(&install, PREVIOUS_DIR), b"tampered").unwrap();

    assert!(restore_previous_into_current(&install).is_err());
    assert!(
        !generation_dir(&install, CURRENT_DIR).is_dir(),
        "an untrusted generation must not be copied into current"
    );
}

#[test]
fn the_pending_generation_is_written_as_a_pair_and_can_be_committed() {
    let tmp = TempDir::new("pending-commit");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());

    stage_pending(&install, &staged, &sidecar).expect("stage");
    assert_eq!(
        fs::read(generation_exe(&install, PENDING_DIR)).unwrap(),
        b"new bytes"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PENDING_DIR))
            .expect("pending sidecar")
            .version,
        "2.0.4"
    );

    install_pending_over_app(&install, &sidecar).expect("install over app");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"new bytes");

    commit_pending(&install).expect("commit");
    assert!(!generation_dir(&install, PENDING_DIR).exists());
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.4"
    );
    assert_eq!(
        fs::read(generation_exe(&install, CURRENT_DIR)).unwrap(),
        b"new bytes"
    );
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
            .unwrap()
            .version,
        "2.0.3",
        "the generation being replaced became previous"
    );
    assert_eq!(
        fs::read(generation_exe(&install, PREVIOUS_DIR)).unwrap(),
        b"old bytes"
    );
}

#[test]
fn staging_rejects_bytes_that_do_not_match_the_signed_digest() {
    let tmp = TempDir::new("pending-toctou");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"changed after verification").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the bytes the signature covers", &signing_key());

    assert!(stage_pending(&install, &staged, &sidecar).is_err());
    assert!(
        !generation_dir(&install, PENDING_DIR).exists(),
        "a mismatched copy must not leave a pending generation behind"
    );
}

#[test]
fn a_rollback_restores_the_pre_update_generation_and_keeps_previous() {
    let tmp = TempDir::new("rollback-generation");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"older bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());

    stage_pending(&install, &staged, &sidecar).expect("stage");
    install_pending_over_app(&install, &sidecar).expect("install the candidate");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"new bytes");

    // This is what roll_back does after a failed probe: the pending candidate is discarded and
    // the generation that was current before the attempt is installed again.
    discard_pending(&install).expect("discard");
    let restored = restore_current_app(&install).expect("restore");

    assert_eq!(restored.generation, Generation::Current);
    assert_eq!(restored.sidecar.version, "2.0.3");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"old bytes");
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
            .unwrap()
            .version,
        "2.0.2",
        "the older fallback generation is not consumed by the rollback"
    );
}

#[test]
fn discard_pending_removes_an_unproven_generation() {
    let tmp = TempDir::new("pending-discard");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    let staged = tmp.path().join("staged.exe");
    fs::write(&staged, b"new bytes").unwrap();
    let sidecar = sidecar_for("2.0.4", b"new bytes", &signing_key());
    stage_pending(&install, &staged, &sidecar).expect("stage");

    discard_pending(&install).expect("discard");

    assert!(!generation_dir(&install, PENDING_DIR).exists());
    assert_eq!(
        load_sidecar(&generation_sidecar(&install, CURRENT_DIR))
            .unwrap()
            .version,
        "2.0.3",
        "discarding pending must not promote it"
    );
}

#[test]
fn commit_without_a_pending_generation_is_an_error() {
    let tmp = TempDir::new("commit-missing");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"old bytes");
    assert!(commit_pending(&install).is_err());
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Self-repair from the resolved baseline
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn restore_copies_the_baseline_when_the_app_is_missing() {
    let tmp = TempDir::new("restore-missing");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(
        fs::read(app_exe(&install)).expect("app exists"),
        b"the trusted baseline"
    );
    assert_eq!(
        sha256_bytes(&fs::read(app_exe(&install)).unwrap()),
        baseline.sidecar.sha256
    );
    assert!(baseline.exe.is_file(), "the baseline is kept, not moved");
}

/// I3: a real repair leaves a machine record. The app consumes this log at start; without it,
/// cutover gate 1's "one deleted-exe repair" evidence does not exist.
#[test]
fn a_restored_app_appends_one_repair_record_and_a_healthy_app_appends_none() {
    let tmp = TempDir::new("repair-log");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );

    // The app already matches: nothing was repaired, so nothing is recorded.
    fs::copy(&baseline.exe, app_exe(&install)).expect("the fixture app is the baseline bytes");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Ok
    );
    assert!(
        !repair_log(&install).exists(),
        "a healthy start must not invent a repair"
    );

    fs::remove_file(app_exe(&install)).expect("the fixture app is deleted");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Restored
    );

    let text = fs::read_to_string(repair_log(&install)).expect("the repair log is written");
    assert_eq!(text.lines().count(), 1, "one repair, one line: {text}");
    let record: serde_json::Value =
        serde_json::from_str(text.trim()).expect("the repair record is JSON");
    assert_eq!(record["kind"], "repaired");
    assert_eq!(record["from"], "baseline");
    assert_eq!(
        record["sha256"], baseline.sidecar.sha256,
        "the record names the bytes that were restored"
    );
    assert!(
        record["ts_ms"].as_u64().is_some_and(|ts| ts > 0),
        "the record is timestamped: {record}"
    );

    // Append-only: a second repair is a second line, never a rewrite of the first.
    fs::remove_file(app_exe(&install)).expect("the fixture app is deleted again");
    assert_eq!(
        verify_or_restore_at_startup(&install, &baseline),
        Restore::Restored
    );
    let text = fs::read_to_string(repair_log(&install)).expect("the repair log is written");
    assert_eq!(text.lines().count(), 2, "repairs append: {text}");
}

/// I3 precedence (round 2): a rollback during a swap restores the app through the same code as
/// a startup repair, but it is not a self-repair. Its outcome is the swap result ("rolled back
/// from X"); writing a repair record too would let the repair verdict overwrite the more
/// specific one on the next start.
#[test]
fn a_swap_rollback_restore_writes_no_repair_record() {
    let tmp = TempDir::new("rollback-no-repair");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"the trusted baseline",
    );
    fs::write(app_exe(&install), b"the failed candidate")
        .expect("the failed candidate is installed over the app");

    let restored = restore_current_app(&install).expect("the rollback restores the trusted pair");

    assert_eq!(restored.sidecar.version, baseline.sidecar.version);
    assert_eq!(
        fs::read(app_exe(&install)).expect("the restored app"),
        b"the trusted baseline",
        "the rollback put the trusted bytes back"
    );
    assert!(
        !repair_log(&install).exists(),
        "a swap rollback is recorded by swap.result.json, not by repair.log"
    );
}

#[test]
fn restore_replaces_a_zero_length_app() {
    let tmp = TempDir::new("restore-empty");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"").unwrap();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"baseline bytes");
}

#[test]
fn restore_replaces_a_corrupt_app() {
    let tmp = TempDir::new("restore-corrupt");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"something else entirely").unwrap();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"baseline bytes");
}

#[test]
fn matching_app_is_left_alone() {
    let tmp = TempDir::new("restore-ok");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    fs::write(app_exe(&install), b"baseline bytes").unwrap();
    let before = fs::metadata(app_exe(&install)).unwrap().modified().ok();

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Ok);
    let after = fs::metadata(app_exe(&install)).unwrap().modified().ok();
    assert_eq!(before, after, "a valid app must not be rewritten");
}

#[test]
fn a_baseline_that_does_not_match_the_sidecar_needs_a_human() {
    let tmp = TempDir::new("baseline-wrong");
    let install = install_dir(&tmp, "install");
    write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"actual baseline bytes",
    );
    // The sidecar names different bytes, so the only copy we could repair from is untrusted.
    let sidecar = sidecar_for("2.0.3", b"expected baseline bytes", &signing_key());
    save_sidecar(&generation_sidecar(&install, CURRENT_DIR), &sidecar).unwrap();

    assert_needs_human(resolve_baseline(&install), "hashes to");
    assert!(
        !app_exe(&install).exists(),
        "an untrusted baseline must not be copied over the app"
    );
}

#[test]
fn a_missing_baseline_needs_a_human() {
    let tmp = TempDir::new("baseline-missing");
    let install = install_dir(&tmp, "install");

    assert_needs_human(resolve_baseline(&install), "missing");
    assert!(!app_exe(&install).exists());
}

#[test]
fn restore_works_when_the_install_path_contains_spaces() {
    let tmp = TempDir::new("spaces");
    let install = install_dir(&tmp, "Program Files/Summrise");
    assert!(install.to_string_lossy().contains(' '));
    let baseline = write_generation(
        &install,
        Generation::Current,
        "2.0.3",
        b"baseline in a spaced path",
    );

    assert_eq!(verify_or_restore(&install, &baseline), Restore::Restored);
    assert_eq!(
        fs::read(app_exe(&install)).unwrap(),
        b"baseline in a spaced path"
    );
}

#[test]
fn a_repair_that_cannot_write_tries_three_times_then_needs_a_human() {
    let tmp = TempDir::new("restore-retry");
    let install = install_dir(&tmp, "install");
    let baseline = write_generation(&install, Generation::Current, "2.0.3", b"baseline bytes");
    // A directory at the app path makes every copy attempt fail, without relying on file
    // permissions (which are a no-op for root in CI containers).
    fs::create_dir_all(app_exe(&install)).expect("block the app path");

    match verify_or_restore(&install, &baseline) {
        Restore::NeedsHuman(why) => {
            assert!(
                why.contains("after 3 attempts"),
                "retry count is part of the report: {why}"
            );
        }
        other => panic!("expected NeedsHuman, got {other:?}"),
    }
}

#[test]
fn restoring_the_current_app_repairs_an_inconsistent_current_from_previous() {
    let tmp = TempDir::new("restore-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt current").unwrap();

    let baseline = restore_current_app(&install).expect("repair from previous");
    assert_eq!(baseline.generation, Generation::Current);
    assert_eq!(baseline.sidecar.version, "2.0.2");
    assert_eq!(fs::read(app_exe(&install)).unwrap(), b"previous bytes");
}

/// The observed gap (2026-10-22): the supervisor booted the previous generation after the
/// current image was deleted, and **no record said so**. The device came back and the evidence
/// gate 1 asks for did not exist.
#[test]
fn booting_the_previous_generation_records_which_generation_was_booted() {
    let tmp = TempDir::new("boot-previous-record");
    let install = install_dir(&tmp, "install");
    let previous = write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::remove_file(generation_exe(&install, CURRENT_DIR))
        .expect("the current generation's image is deleted");

    let baseline = restore_from_previous_at_startup(&install).expect("boot previous");
    assert_eq!(baseline.sidecar.version, "2.0.2");

    let text = fs::read_to_string(repair_log(&install)).expect("a record exists");
    assert_eq!(text.lines().count(), 1, "one repair, one line: {text}");
    let record: serde_json::Value = serde_json::from_str(text.trim()).expect("the record is JSON");
    assert_eq!(record["kind"], "repaired");
    assert_eq!(
        record["from"], "previous",
        "the record says which generation was booted, not just that something happened"
    );
    assert_eq!(record["sha256"], previous.sidecar.sha256);
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// The restart budget
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn next_action_allows_three_restarts_and_then_gives_up() {
    assert_eq!(next_action(0, false), Action::Start);
    assert_eq!(next_action(0, true), Action::RetryAfterMs(1_000));
    assert_eq!(next_action(1, true), Action::RetryAfterMs(2_000));
    assert_eq!(next_action(2, true), Action::RetryAfterMs(4_000));
    assert_eq!(next_action(3, true), Action::GiveUp);
    assert_eq!(
        next_action(u8::MAX, true),
        Action::GiveUp,
        "the guard must not wrap or index past the table"
    );
}

#[test]
fn the_restart_budget_gives_up_on_consecutive_failures() {
    let mut budget = RestartBudget::new();
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1);
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(2_000)
    );
    assert_eq!(budget.attempts(), 2);
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(1)),
        Action::RetryAfterMs(4_000)
    );
    assert_eq!(budget.attempts(), 3);
    assert_eq!(budget.on_child_exit(Duration::from_secs(1)), Action::GiveUp);
    assert_eq!(budget.attempts(), 3);
}

#[test]
fn the_restart_budget_resets_after_a_stable_child() {
    let mut budget = RestartBudget::new();
    for _ in 0..MAX_RESTARTS {
        assert!(matches!(
            budget.on_child_exit(Duration::from_secs(1)),
            Action::RetryAfterMs(_)
        ));
    }
    assert_eq!(budget.attempts(), 3);
    // The next child lived long enough that its exit starts a new sequence, not give-up.
    assert_eq!(
        budget.on_child_exit(Duration::from_millis(STABLE_AFTER_MS)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1, "a stable life resets the sequence");
    // And a second stable child does it again.
    assert_eq!(
        budget.on_child_exit(Duration::from_secs(120)),
        Action::RetryAfterMs(1_000)
    );
    assert_eq!(budget.attempts(), 1);
}

#[test]
fn the_restart_budget_is_not_reset_one_millisecond_before_stable() {
    let mut budget = RestartBudget::new();
    for _ in 0..MAX_RESTARTS {
        budget.on_child_exit(Duration::from_secs(1));
    }
    assert_eq!(
        budget.on_child_exit(Duration::from_millis(STABLE_AFTER_MS - 1)),
        Action::GiveUp
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// The request parser and the result shape
// ─────────────────────────────────────────────────────────────────────────────────────────────

fn request_bytes(at_ms: u64, version: &str, sha256: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "requested_at_ms": at_ms,
        "version": version,
        "sha256": sha256,
    }))
    .unwrap()
}

#[test]
fn a_fresh_request_parses() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    match parse_swap_request(&bytes, 1_000_500) {
        SwapRequestState::Valid(request) => {
            assert_eq!(request.version, "2.0.4");
            assert_eq!(request.sha256, sha);
        }
        other => panic!("expected Valid, got {other:?}"),
    }
}

#[test]
fn a_request_at_the_ten_minute_boundary_is_still_valid() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    assert!(matches!(
        parse_swap_request(&bytes, 1_000_000 + SWAP_REQUEST_TIMEOUT_MS),
        SwapRequestState::Valid(_)
    ));
}

#[test]
fn an_old_request_is_refused_and_never_retried() {
    let sha = sha256_bytes(b"new release");
    let bytes = request_bytes(1_000_000, "2.0.4", &sha);
    match parse_swap_request(&bytes, 1_000_000 + SWAP_REQUEST_TIMEOUT_MS + 1) {
        SwapRequestState::TooOld { request, age_ms } => {
            assert_eq!(request.version, "2.0.4");
            assert_eq!(age_ms, SWAP_REQUEST_TIMEOUT_MS + 1);
        }
        other => panic!("expected TooOld, got {other:?}"),
    }
}

#[test]
fn a_garbage_request_is_refused() {
    assert!(matches!(
        parse_swap_request(b"", 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    assert!(matches!(
        parse_swap_request(b"{not json", 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // Unknown fields are not silently ignored: the request is a contract, not a bag.
    let unknown = br#"{"requested_at_ms":5,"version":"2.0.4","sha256":"0000000000000000000000000000000000000000000000000000000000000000","extra":1}"#;
    assert!(matches!(
        parse_swap_request(unknown, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // A version that would make the signed message ambiguous is not a request.
    let newline = serde_json::to_vec(&json!({
        "requested_at_ms": 5,
        "version": "2.0.4\nx",
        "sha256": sha256_bytes(b"x"),
    }))
    .unwrap();
    assert!(matches!(
        parse_swap_request(&newline, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
    // Nor is a malformed digest.
    let bad_sha = request_bytes(5, "2.0.4", "not-a-digest");
    assert!(matches!(
        parse_swap_request(&bad_sha, 1_000_000),
        SwapRequestState::Invalid(_)
    ));
}

#[test]
fn a_missing_request_file_is_missing_not_malformed() {
    let tmp = TempDir::new("request-missing");
    assert_eq!(
        read_swap_request(&tmp.path().join("swap.request.json"), 1_000_000),
        SwapRequestState::Missing
    );
}

#[test]
fn the_result_json_is_the_documented_contract() {
    let sha256 = "ab".repeat(32);
    let applied = serde_json::to_string(&SwapResult::applied("2.0.4", &sha256, 42)).unwrap();
    assert_eq!(
        applied,
        format!(
            r#"{{"outcome":"applied","version":"2.0.4","sha256":"{sha256}","at_ms":42,"reason_kind":"none"}}"#
        )
    );

    let rolled_back = serde_json::to_string(&SwapResult::rolled_back(
        "2.0.4",
        &sha256,
        43,
        "health failed",
    ))
    .unwrap();
    assert_eq!(
        rolled_back,
        format!(
            r#"{{"outcome":"rolled_back","version":"2.0.4","sha256":"{sha256}","at_ms":43,"reason":"health failed","reason_kind":"rollback"}}"#
        )
    );

    let refused = serde_json::to_string(&SwapResult::refused(44, "request was old")).unwrap();
    assert_eq!(
        refused,
        r#"{"outcome":"refused","at_ms":44,"reason":"request was old","reason_kind":"unspecified"}"#,
        "a request that never reached a verified pair has no digest to name"
    );

    let refused_verified = serde_json::to_string(&SwapResult::refused_verified(
        &sha256,
        45,
        "the request named another version",
    ))
    .unwrap();
    assert_eq!(
        refused_verified,
        format!(
            r#"{{"outcome":"refused","sha256":"{sha256}","at_ms":45,"reason":"the request named another version","reason_kind":"unspecified"}}"#
        ),
        "a refusal after verification names the artifact it did not install"
    );
}

#[test]
fn a_result_round_trips_through_its_file() {
    let tmp = TempDir::new("result-file");
    let path = tmp.path().join("swap.result.json");
    let result = SwapResult::applied("2.0.4", "cd".repeat(32), 42);
    write_swap_result(&path, &result).expect("write");
    let parsed: SwapResult = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(parsed, result);
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Health: the body, not the status line
// ─────────────────────────────────────────────────────────────────────────────────────────────

fn health_response(version: &str, pid: u32) -> String {
    let body = format!(r#"{{"status":"ok","version":"{version}","pid":{pid}}}"#);
    format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
}

#[test]
fn health_json_proves_the_expected_build() {
    let response = health_response("2.0.4", 4321);
    let document = parse_health_response(response.as_bytes(), "2.0.4", 4321).expect("healthy");
    assert_eq!(document.status, "ok");
    assert_eq!(document.version, "2.0.4");
    assert_eq!(document.pid, 4321);
}

#[test]
fn health_json_with_the_wrong_version_is_not_proof() {
    let response = health_response("2.0.3", 4321);
    match parse_health_response(response.as_bytes(), "2.0.4", 4321) {
        Err(HealthError::WrongVersion { expected, got }) => {
            assert_eq!(expected, "2.0.4");
            assert_eq!(got, "2.0.3");
        }
        other => panic!("expected WrongVersion, got {other:?}"),
    }
}

#[test]
fn health_json_with_the_wrong_pid_is_not_proof() {
    let response = health_response("2.0.4", 1111);
    match parse_health_response(response.as_bytes(), "2.0.4", 4321) {
        Err(HealthError::WrongPid { expected, got }) => {
            assert_eq!(expected, 4321);
            assert_eq!(got, 1111);
        }
        other => panic!("expected WrongPid, got {other:?}"),
    }
}

#[test]
fn health_json_with_a_non_ok_status_is_not_proof() {
    let body = r#"{"status":"degraded","version":"2.0.4","pid":1}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::NotOk(status)) if status == "degraded"
    ));
}

#[test]
fn a_non_200_health_answer_is_not_proof() {
    let body = r#"{"status":"ok","version":"2.0.4","pid":1}"#;
    let response = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::Status(503))
    ));
}

#[test]
fn a_non_json_health_body_is_not_proof() {
    let body = "OK";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::Malformed(_))
    ));
}

fn serve_health(responses: Vec<String>) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(_) => break,
            };
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, server)
}

#[test]
fn two_matching_health_answers_prove_the_build() {
    let (port, server) = serve_health(vec![
        health_response("2.0.4", 4321),
        health_response("2.0.4", 4321),
    ]);
    assert!(wait_healthy(
        port,
        "2.0.4",
        4321,
        Duration::from_secs(2),
        || false
    ));
    server.join().unwrap();
}

#[test]
fn one_health_answer_is_not_two_consecutive_probes() {
    let (port, server) = serve_health(vec![health_response("2.0.4", 4321)]);
    assert!(
        !wait_healthy(port, "2.0.4", 4321, Duration::from_millis(700), || false),
        "a single 200 must not satisfy the two-probe requirement"
    );
    server.join().unwrap();
}

#[test]
fn a_stop_interrupts_the_health_wait() {
    // Port 1 never answers; the stop must end the wait without spending its ten seconds.
    let started = Instant::now();
    assert!(!wait_healthy(
        1,
        "2.0.4",
        4321,
        Duration::from_secs(10),
        || true
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the stop returned in {:?}",
        started.elapsed()
    );
}

#[test]
fn health_answers_from_the_wrong_build_never_pass() {
    let (port, server) = serve_health(vec![
        health_response("2.0.3", 4321),
        health_response("2.0.3", 4321),
    ]);
    assert!(!wait_healthy(
        port,
        "2.0.4",
        4321,
        Duration::from_millis(700),
        || false
    ));
    server.join().unwrap();
}

#[test]
fn the_install_token_is_64_hex_characters_and_a_newline() {
    let zeroes = token_text(&[0u8; TOKEN_BYTES]);
    assert_eq!(
        zeroes.len(),
        65,
        "32 bytes become 64 hex characters plus a newline"
    );
    assert_eq!(zeroes, format!("{}\n", "0".repeat(64)));
    assert_eq!(zeroes.as_bytes()[64], b'\n');
    assert!(zeroes.as_bytes()[..64]
        .iter()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));

    let mut bytes = [0u8; TOKEN_BYTES];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(7).wrapping_add(1);
    }
    let text = token_text(&bytes);
    assert_eq!(text.len(), 65);
    assert!(
        text[..64].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "the token is lower-hex: {text:?}"
    );
    assert!(text.ends_with('\n'));
}

#[test]
fn the_install_token_is_minted_only_when_absent() {
    assert_eq!(token_action(false), TokenAction::Create);
    assert_eq!(
        token_action(true),
        TokenAction::Keep,
        "an existing token must not be rewritten (the installer is idempotent)"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Keys, sidecars and configuration (unchanged contracts)
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn a_valid_hex_key_parses() {
    let key = signing_key();
    let hex = hex_encode(&key.verifying_key().to_bytes());
    assert_eq!(
        parse_pubkey(&hex).expect("the test key is a valid curve point"),
        key.verifying_key()
    );
}

#[test]
fn a_malformed_key_is_a_typed_error() {
    assert_eq!(parse_pubkey("zz"), Err(SigError::BadPubkey));
    assert_eq!(parse_pubkey("0011"), Err(SigError::BadPubkey));
    assert_eq!(parse_pubkey("0"), Err(SigError::BadPubkey));
}

#[test]
fn the_placeholder_key_is_refused_by_name() {
    assert_eq!(
        parse_pubkey(PLACEHOLDER_PUBKEY_HEX),
        Err(SigError::Placeholder),
        "a placeholder build must say so, not report a malformed key"
    );
}

#[test]
fn the_build_time_key_seam_is_what_the_binary_embeds() {
    match option_env!("SUMMRISE_LAUNCHER_PUBKEY") {
        Some(key) => assert_eq!(LAUNCHER_PUBKEY_HEX, key),
        None => {
            assert_eq!(LAUNCHER_PUBKEY_HEX, PLACEHOLDER_PUBKEY_HEX);
            assert_eq!(
                parse_pubkey(LAUNCHER_PUBKEY_HEX),
                Err(SigError::Placeholder)
            );
        }
    }
}

#[test]
fn a_genuine_sidecar_verifies() {
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Ok(())
    );
}

#[test]
fn a_tampered_version_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.version = "2.0.4".to_string();
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn a_tampered_channel_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.channel = "canary".to_string();
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature),
        "the channel is part of the signed message"
    );
}

#[test]
fn a_channel_with_a_newline_is_refused() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.channel = "stable\nand-more".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedChannel(_))
    ));
}

#[test]
fn a_tampered_hash_does_not_verify() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    let mut sha = sidecar.sha256.clone();
    sha.replace_range(0..1, if sha.starts_with('0') { "1" } else { "0" });
    sidecar.sha256 = sha;
    assert_eq!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn another_key_does_not_verify() {
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    let other = SigningKey::from_bytes(&OTHER_SEED);
    assert_eq!(
        verify_signature(&sidecar, &other.verifying_key()),
        Err(SigError::BadSignature)
    );
}

#[test]
fn a_malformed_signature_is_named_as_such() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.signature = "zz".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedSignature(_))
    ));
}

#[test]
fn a_malformed_hash_is_named_as_such() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.sha256 = "not-a-digest".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedSha(_))
    ));
}

#[test]
fn a_version_with_a_newline_is_refused() {
    let mut sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    sidecar.version = "2.0.3\nand-more".to_string();
    assert!(matches!(
        verify_signature(&sidecar, &signing_key().verifying_key()),
        Err(SigError::MalformedVersion(_))
    ));
}

#[test]
fn sidecar_round_trips_through_json() {
    let tmp = TempDir::new("sidecar");
    let path = tmp.path().join("sidecar.json");
    let sidecar = sidecar_for("2.0.3", b"binary bytes", &signing_key());
    save_sidecar(&path, &sidecar).expect("save");
    assert_eq!(load_sidecar(&path).expect("load"), sidecar);
}

#[test]
fn a_staged_pair_passes_its_signature_and_digest_checks() {
    let tmp = TempDir::new("staged-pair");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());

    let pair = validate_staged_pair(&exe, &sidecar_path, &pubkey).expect("valid pair");
    assert_eq!(pair.sidecar.version, "2.0.4");
    assert_eq!(pair.exe, exe);
}

#[test]
fn a_staged_pair_with_a_bad_digest_is_refused_before_it_is_used() {
    let tmp = TempDir::new("staged-bad-digest");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"different bytes", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let pubkey = hex_encode(signing_key().verifying_key().as_bytes());

    let error = validate_staged_pair(&exe, &sidecar_path, &pubkey).unwrap_err();
    assert!(error.contains("does not match"), "{error}");
}

#[test]
fn an_unkeyed_build_refuses_a_staged_pair_by_name() {
    let tmp = TempDir::new("staged-placeholder");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
    save_sidecar(&sidecar_path, &sidecar).unwrap();

    let error = validate_staged_pair(&exe, &sidecar_path, PLACEHOLDER_PUBKEY_HEX).unwrap_err();
    assert!(error.contains("placeholder release key"), "{error}");
}

/// C1, the other direction: the launcher key owns the first generation, the release key owns
/// every update. A staged sidecar the app wrote from a release-key-signed manifest therefore
/// cannot be accepted under the launcher key, and a sidecar signed with the launcher key cannot
/// pass the staged check.
#[test]
fn a_staged_sidecar_signed_with_the_launcher_key_does_not_verify_with_the_release_key() {
    let tmp = TempDir::new("staged-launcher-key");
    let exe = tmp.path().join("summrise-device.new.exe");
    let sidecar_path = tmp.path().join("summrise-device.new.json");
    fs::write(&exe, b"the new build").unwrap();
    let launcher_key = SigningKey::from_bytes(&TEST_SEED);
    let release_key = SigningKey::from_bytes(&OTHER_SEED);
    let sidecar = sidecar_for("2.0.4", b"the new build", &launcher_key);
    save_sidecar(&sidecar_path, &sidecar).unwrap();
    let release_hex = hex_encode(release_key.verifying_key().as_bytes());

    let error = validate_staged_pair(&exe, &sidecar_path, &release_hex)
        .expect_err("a launcher-key-signed update must not pass the staged check");
    assert!(
        error.contains("signature does not verify"),
        "the staged check must report a signature, not a digest: {error}"
    );

    // The same pair signed by the release key is the one the staged check accepts: the refusal
    // above is the key, not the artifact.
    save_sidecar(
        &sidecar_path,
        &sidecar_for("2.0.4", b"the new build", &release_key),
    )
    .unwrap();
    assert!(validate_staged_pair(&exe, &sidecar_path, &release_hex).is_ok());
}

/// The release key is its own compile-time seam, so unkeyed builds fail closed on updates even
/// when the launcher key is configured (and the seed baseline still works).
#[test]
fn the_staged_check_uses_the_release_key_seam() {
    match option_env!("SUMMRISE_RELEASE_PUBKEY") {
        Some(key) => assert_eq!(RELEASE_PUBKEY_HEX, key),
        None => {
            assert_eq!(RELEASE_PUBKEY_HEX, PLACEHOLDER_PUBKEY_HEX);
            let tmp = TempDir::new("staged-release-seam");
            let exe = tmp.path().join("summrise-device.new.exe");
            let sidecar_path = tmp.path().join("summrise-device.new.json");
            fs::write(&exe, b"the new build").unwrap();
            let sidecar = sidecar_for("2.0.4", b"the new build", &signing_key());
            save_sidecar(&sidecar_path, &sidecar).unwrap();

            let error = validate_staged_update(&exe, &sidecar_path).unwrap_err();
            assert!(
                error.contains("placeholder release key"),
                "an unkeyed launcher must refuse updates by name: {error}"
            );
        }
    }
}

#[test]
fn port_defaults_to_7737() {
    let config = parse_config(&[], Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.port, DEFAULT_PORT);
    assert_eq!(config.data, Path::new("/opt/Summrise/data"));
}

#[test]
fn port_comes_from_the_environment_when_no_flag_is_given() {
    let config = parse_config(&[], Path::new("/opt/Summrise"), Some("19000")).unwrap();
    assert_eq!(config.port, 19000);
}

#[test]
fn the_port_flag_beats_the_environment() {
    let args = vec!["--port".to_string(), "19001".to_string()];
    let config = parse_config(&args, Path::new("/opt/Summrise"), Some("19000")).unwrap();
    assert_eq!(config.port, 19001);
}

#[test]
fn install_and_data_flags_are_read() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
    ];
    let config = parse_config(&args, Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.install, Path::new("/srv/Summrise"));
    assert_eq!(config.data, Path::new("/var/lib/summrise"));
}

#[test]
fn an_invalid_port_is_an_error() {
    let args = vec!["--port".to_string(), "not-a-port".to_string()];
    assert!(parse_config(&args, Path::new("/opt/Summrise"), None).is_err());
    let args = vec!["--port".to_string(), "0".to_string()];
    assert!(parse_config(&args, Path::new("/opt/Summrise"), None).is_err());
}

#[test]
fn the_service_name_defaults_to_the_installers_name() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--port".to_string(),
        "19001".to_string(),
    ];
    let (name, flags) = parse_service_args(&args, "SummriseLaunch").unwrap();
    assert_eq!(name, "SummriseLaunch");
    assert_eq!(flags, args, "nothing but the name flag is consumed here");
}

/// C3: a supervised install must be armable without starting a second app. The launcher takes
/// the two console flags itself, persists them beside the install token, and the app reads that
/// file; the service argv does not need them.
#[test]
fn the_console_flags_are_split_from_the_launcher_args_and_persisted() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
        "--console-url".to_string(),
        "https://console.example.test".to_string(),
        "--console-token-file".to_string(),
        "/var/lib/summrise/console-token.json".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the console flags parse");
    assert_eq!(
        rest,
        vec![
            "--install".to_string(),
            "/srv/Summrise".to_string(),
            "--data".to_string(),
            "/var/lib/summrise".to_string(),
        ],
        "the app's own flags are what is left for parse_config"
    );
    let link = link.expect("both flags make a console link");
    assert_eq!(link.url.as_deref(), Some("https://console.example.test"));
    assert_eq!(
        link.token_file.as_deref(),
        Some(Path::new("/var/lib/summrise/console-token.json"))
    );
    assert_eq!(
        (link.mesh_broker, link.mesh_relay, link.mesh_stun),
        (None, None, None),
        "an install with no mesh writes no mesh facts"
    );
}

/// A supervised install may join the mesh without a console, and vice versa: one file carries
/// both, and only the facts the operator named.
#[test]
fn the_mesh_flags_are_split_out_and_persisted_without_a_console() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--data".to_string(),
        "/var/lib/summrise".to_string(),
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "127.0.0.1:9000".to_string(),
        "--mesh-stun".to_string(),
        "203.0.113.10:3478".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the mesh flags parse");
    assert_eq!(
        rest,
        vec![
            "--install".to_string(),
            "/srv/Summrise".to_string(),
            "--data".to_string(),
            "/var/lib/summrise".to_string(),
        ],
        "the mesh flags reach the file, not the service argv"
    );
    let link = link.expect("the mesh facts make a link");
    assert_eq!(link.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(link.mesh_relay.as_deref(), Some("127.0.0.1:9000"));
    assert_eq!(
        link.mesh_stun.as_deref(),
        Some("203.0.113.10:3478"),
        "the reflector reaches the file, not the service argv"
    );
    assert_eq!(
        (link.url, link.token_file),
        (None, None),
        "a mesh-only install names no console"
    );
}

#[test]
fn a_mesh_relay_without_a_broker_is_refused() {
    let args = vec!["--mesh-relay".to_string(), "127.0.0.1:9000".to_string()];
    let error =
        split_console_args(&args).expect_err("a relay with no rendezvous can never be reached");
    assert!(error.contains("--mesh-broker"), "{error}");
}

#[test]
fn a_mesh_stun_without_a_broker_is_refused() {
    let args = vec!["--mesh-stun".to_string(), "203.0.113.10:3478".to_string()];
    let error = split_console_args(&args)
        .expect_err("a reflector with nowhere to publish its address is a half-fact");
    assert!(error.contains("--mesh-broker"), "{error}");
}

#[test]
fn a_mesh_broker_without_a_relay_is_a_direct_only_link() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("a broker alone is complete");
    assert!(rest.is_empty());
    let link = link.expect("a broker alone makes a link");
    assert_eq!(link.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(link.mesh_relay, None);
    assert_eq!(link.mesh_stun, None);
}

/// The launcher refuses a broker the rendezvous client would refuse later: the installer would
/// otherwise register a service that can only fail at startup, with the failure in the service
/// log rather than in the operator's `--install-service` output. `https` is a shape it accepts,
/// but only together with the pin that authenticates it.
#[test]
fn a_mesh_broker_that_is_not_an_http_origin_is_refused() {
    for broker in [
        "",
        "127.0.0.1:8080",
        "ftp://broker.example.test",
        "http://",
        "http://broker.example.test/path",
        "http://broker.example.test?query",
    ] {
        let args = vec!["--mesh-broker".to_string(), broker.to_string()];
        let error = split_console_args(&args)
            .expect_err("a broker origin the rendezvous cannot use is refused");
        assert!(
            error.contains("--mesh-broker"),
            "{broker:?} must be refused by the flag that names it: {error}"
        );
    }

    let https_without_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test".to_string(),
    ];
    let error = split_console_args(&https_without_pin)
        .expect_err("an https broker without a pin is unauthenticated");
    assert!(error.contains("--mesh-broker-pin"), "{error}");

    let https_with_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test:8443".to_string(),
        "--mesh-broker-pin".to_string(),
        "ab".repeat(32),
    ];
    let (rest, link) =
        split_console_args(&https_with_pin).expect("https with a pin is the TLS shape");
    assert!(rest.is_empty());
    let link = link.expect("the mesh facts make a link");
    assert_eq!(
        link.mesh_broker.as_deref(),
        Some("https://broker.example.test:8443")
    );
    assert_eq!(
        link.mesh_broker_pin.as_deref(),
        Some("ab".repeat(32).as_str())
    );
}

#[test]
fn a_pin_is_refused_without_a_broker_or_with_a_plaintext_one() {
    let pin = "ab".repeat(32);
    let pin_only = vec!["--mesh-broker-pin".to_string(), pin.clone()];
    let error = split_console_args(&pin_only).expect_err("a pin nothing dials is a half-fact");
    assert!(error.contains("--mesh-broker"), "{error}");

    let pin_with_http = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-broker-pin".to_string(),
        pin.clone(),
    ];
    let error = split_console_args(&pin_with_http)
        .expect_err("a pin with a plaintext broker would never be used");
    assert!(error.contains("--mesh-broker-pin"), "{error}");

    let next_without_pin = vec![
        "--mesh-broker".to_string(),
        "https://broker.example.test".to_string(),
        "--mesh-broker-pin-next".to_string(),
        pin,
    ];
    let error =
        split_console_args(&next_without_pin).expect_err("a rotation pin needs a current one");
    assert!(error.contains("--mesh-broker-pin"), "{error}");
}

/// The relay is a socket address in the app, so the launcher refuses the same spellings rather
/// than persisting one that can only fail when the service next starts.
#[test]
fn a_mesh_relay_that_is_not_a_socket_address_is_refused() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "not-an-address".to_string(),
    ];
    let error = split_console_args(&args)
        .expect_err("a relay the app cannot dial is refused before it is persisted");
    assert!(error.contains("--mesh-relay"), "{error}");
}

/// The reflector is a socket address in the app, so the launcher refuses the same spellings
/// rather than persisting one that can only fail when the service next starts.
#[test]
fn a_mesh_stun_that_is_not_a_socket_address_is_refused() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-stun".to_string(),
        "not-an-address".to_string(),
    ];
    let error = split_console_args(&args)
        .expect_err("a reflector the app cannot dial is refused before it is persisted");
    assert!(error.contains("--mesh-stun"), "{error}");
}

/// An unknown flag is not a launcher flag and must still reach `parse_config`, which refuses it
/// by name. Splitting the remote flags must not become a place unknown arguments disappear.
#[test]
fn an_unknown_flag_still_reaches_parse_config_and_is_refused() {
    let args = vec![
        "--install".to_string(),
        "/srv/Summrise".to_string(),
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--bogus".to_string(),
        "value".to_string(),
    ];

    let (rest, link) = split_console_args(&args).expect("the known flags parse");
    assert!(link.is_some(), "the mesh flag is still persisted");
    let error = parse_config(&rest, Path::new("/opt/Summrise"), None)
        .expect_err("the unknown flag is not a launcher flag");
    assert!(error.contains("--bogus"), "{error}");
}

#[test]
fn a_lone_console_flag_is_a_configuration_error() {
    let args = vec![
        "--console-url".to_string(),
        "https://console.example.test".to_string(),
    ];
    let error = split_console_args(&args).expect_err("a URL without a token file is incomplete");
    assert!(error.contains("--console-token-file"), "{error}");
}

#[test]
fn the_service_argv_names_the_install_data_and_port_the_app_is_given() {
    use std::ffi::OsString;

    let install = Path::new("/srv/Summrise");
    let data = Path::new("/var/lib/summrise");
    let argv = service_launch_arguments(install, data, 19_001);
    assert_eq!(
        argv,
        vec![
            OsString::from("service"),
            OsString::from("--install"),
            install.as_os_str().to_os_string(),
            OsString::from("--data"),
            data.as_os_str().to_os_string(),
            OsString::from("--port"),
            OsString::from("19001"),
        ]
    );
    assert_eq!(
        console_link(data),
        Path::new("/var/lib/summrise/console.json"),
        "the console link travels with the data directory the argv names"
    );
}

#[test]
fn the_app_child_argv_carries_the_release_facts_from_the_booted_sidecar() {
    use std::ffi::OsString;

    let config = Config {
        install: PathBuf::from("/srv/Summrise"),
        data: PathBuf::from("/var/lib/summrise"),
        port: 19_001,
    };
    let sidecar = Sidecar {
        version: "2.0.3".to_owned(),
        channel: "canary".to_owned(),
        sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
        signature: "00".repeat(64),
    };

    let argv = app_arguments(&config, &sidecar);

    assert_eq!(
        argv,
        vec![
            OsString::from("--install"),
            config.install.as_os_str().to_os_string(),
            OsString::from("--data"),
            config.data.as_os_str().to_os_string(),
            OsString::from("--port"),
            OsString::from("19001"),
            OsString::from("--release-version"),
            OsString::from("2.0.3"),
            OsString::from("--release-sha"),
            OsString::from("b1946ac92492d2347c6235b4d2611184"),
            OsString::from("--release-channel"),
            OsString::from("canary"),
            OsString::from("--token-file"),
            install_token(&config.data).as_os_str().to_os_string(),
        ],
        "the app records one release identity: version, digest and channel from the sidecar \
             the launcher actually booted"
    );
}

#[test]
fn a_mesh_only_link_is_written_without_console_fields() {
    let tmp = TempDir::new("mesh-link");
    let data = tmp.path().join("data");
    let link = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:8080".to_string()),
        mesh_relay: Some("127.0.0.1:9000".to_string()),
        mesh_stun: Some("203.0.113.10:3478".to_string()),
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };

    write_console_link(&data, &link).expect("the mesh link is writable");

    let written = fs::read_to_string(console_link(&data)).expect("the link is readable");
    let parsed: serde_json::Value = serde_json::from_str(&written).expect("the link is JSON");
    assert_eq!(parsed["mesh_broker"], "http://127.0.0.1:8080");
    assert_eq!(parsed["mesh_relay"], "127.0.0.1:9000");
    assert_eq!(parsed["mesh_stun"], "203.0.113.10:3478");
    assert!(
        parsed.get("url").is_none() && parsed.get("token_file").is_none(),
        "a mesh-only install names no console: {written}"
    );
    let round_trip: ConsoleLink =
        serde_json::from_str(&written).expect("the link the app reads is this type");
    assert_eq!(
        round_trip, link,
        "the file round-trips through the same type"
    );
}

/// The `--install-service` link path: the three mesh flags are split from the launcher argv,
/// prepared for persistence, and written together. This is the same pure path the Windows
/// installer calls before registering the service.
#[test]
fn an_install_service_link_with_three_mesh_flags_writes_all_three() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://127.0.0.1:8080".to_string(),
        "--mesh-relay".to_string(),
        "127.0.0.1:9000".to_string(),
        "--mesh-stun".to_string(),
        "203.0.113.10:3478".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("the three mesh flags parse");
    assert!(rest.is_empty(), "the launcher owns all three flags");
    let link = link.expect("three mesh flags make a link");

    let tmp = TempDir::new("install-service-three-mesh");
    let data = tmp.path().join("data");
    let link = link_to_persist(&data, &link).expect("the link is prepared");
    write_console_link(&data, &link).expect("the link is written");

    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(
        written.mesh_broker.as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert_eq!(written.mesh_relay.as_deref(), Some("127.0.0.1:9000"));
    assert_eq!(written.mesh_stun.as_deref(), Some("203.0.113.10:3478"));
}

#[test]
fn a_files_shared_root_is_split_and_persisted() {
    let tmp = TempDir::new("files-shared-link");
    let shared_root = tmp.path().join("shared");
    let args = vec![
        "--files-shared-root".to_string(),
        shared_root.to_str().expect("UTF-8 path").to_owned(),
    ];
    let (rest, link) = split_console_args(&args).expect("the files root parses");
    assert!(rest.is_empty(), "the launcher owns the files flag");
    let link = link.expect("a files root alone is a link to persist");
    assert_eq!(
        link.files_shared_root.as_deref(),
        Some(shared_root.as_path())
    );

    let data = tmp.path().join("data");
    let prepared = link_to_persist(&data, &link).expect("the root is made absolute");
    write_console_link(&data, &prepared).expect("the link is written");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(
        written.files_shared_root.as_deref(),
        Some(shared_root.as_path())
    );
}

/// A rewrite that names the mesh but not a reflector must carry the installed one forward:
/// dropping it would silently disable the direct path the previous install configured.
#[test]
fn a_mesh_rewrite_keeps_the_persisted_stun_reflector() {
    let tmp = TempDir::new("mesh-stun-preserve");
    let data = tmp.path().join("data");
    let installed = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:8080".to_string()),
        mesh_relay: Some("127.0.0.1:9000".to_string()),
        mesh_stun: Some("203.0.113.10:3478".to_string()),
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    write_console_link(&data, &installed).expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("http://127.0.0.1:9090".to_string()),
        mesh_relay: Some("127.0.0.1:9001".to_string()),
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(
        prepared.mesh_stun.as_deref(),
        Some("203.0.113.10:3478"),
        "the reflector survives a broker/relay rewrite"
    );
    write_console_link(&data, &prepared).expect("the rewrite is writable");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(written.mesh_stun.as_deref(), Some("203.0.113.10:3478"));

    let replaced = ConsoleLink {
        mesh_stun: Some("198.51.100.20:3478".to_string()),
        ..rewrite
    };
    let prepared = link_to_persist(&data, &replaced).expect("the replacement is prepared");
    assert_eq!(
        prepared.mesh_stun.as_deref(),
        Some("198.51.100.20:3478"),
        "a named reflector replaces the installed one"
    );
}

/// A rewrite that names the mesh but not the pins must carry the installed trust forward:
/// dropping it would lock every client out of a TLS broker.
#[test]
fn a_mesh_rewrite_keeps_the_persisted_pins() {
    let tmp = TempDir::new("mesh-pin-preserve");
    let data = tmp.path().join("data");
    let pin = "ab".repeat(32);
    let pin_next = "cd".repeat(32);
    let installed = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("https://broker.example.test:8443".to_string()),
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: Some(pin.clone()),
        mesh_broker_pin_next: Some(pin_next.clone()),
        mesh_broker_allow_insecure: Some(true),
        files_shared_root: None,
    };
    write_console_link(&data, &installed).expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: None,
        token_file: None,
        mesh_broker: Some("https://broker.example.test:8443".to_string()),
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(prepared.mesh_broker_pin.as_deref(), Some(pin.as_str()));
    assert_eq!(
        prepared.mesh_broker_pin_next.as_deref(),
        Some(pin_next.as_str())
    );
    assert_eq!(prepared.mesh_broker_allow_insecure, Some(true));

    write_console_link(&data, &prepared).expect("the rewrite is writable");
    let written: ConsoleLink = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is the launcher's type");
    assert_eq!(written.mesh_broker_pin, Some(pin));
    assert_eq!(written.mesh_broker_pin_next, Some(pin_next));
}

/// The insecure opt-in is a bare switch; it is persisted as a JSON boolean for the app.
#[test]
fn the_allow_insecure_switch_is_persisted_as_a_boolean() {
    let args = vec![
        "--mesh-broker".to_string(),
        "http://10.0.0.5:8080".to_string(),
        "--mesh-broker-allow-insecure".to_string(),
    ];
    let (rest, link) = split_console_args(&args).expect("the switch parses");
    assert!(rest.is_empty(), "the switch is a launcher flag: {rest:?}");
    let link = link.expect("the mesh fact makes a link");
    assert_eq!(link.mesh_broker_allow_insecure, Some(true));

    let tmp = TempDir::new("mesh-allow-insecure");
    let data = tmp.path().join("data");
    write_console_link(&data, &link).expect("the link is writable");
    let written: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(console_link(&data)).expect("the link is readable"),
    )
    .expect("the link is JSON");
    assert_eq!(written["mesh_broker_allow_insecure"], true);
}

/// A console-only rewrite must not graft a reflector onto a link with no broker: the app would
/// refuse the file as a half-fact.
#[test]
fn a_console_only_rewrite_does_not_graft_a_mesh_stun() {
    let tmp = TempDir::new("mesh-stun-no-graft");
    let data = tmp.path().join("data");
    write_console_link(
        &data,
        &ConsoleLink {
            url: None,
            token_file: None,
            mesh_broker: Some("http://127.0.0.1:8080".to_string()),
            mesh_relay: None,
            mesh_stun: Some("203.0.113.10:3478".to_string()),
            mesh_broker_pin: None,
            mesh_broker_pin_next: None,
            mesh_broker_allow_insecure: None,
            files_shared_root: None,
        },
    )
    .expect("the installed link is writable");

    let rewrite = ConsoleLink {
        url: Some("https://console.example.test".to_string()),
        token_file: Some(data.join("console-token.json")),
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };
    let prepared = link_to_persist(&data, &rewrite).expect("the rewrite is prepared");
    assert_eq!(prepared.mesh_stun, None);
}

/// Every combination of the two features is written as the file describes: the fields the
/// operator named are present, and every absent field is omitted rather than written as null.
#[test]
fn every_combination_of_remote_facts_is_written_with_only_the_named_fields() {
    let console = [
        "--console-url",
        "https://console.example.test",
        "--console-token-file",
        "/var/lib/summrise/console-token.json",
    ];
    let mesh = [
        "--mesh-broker",
        "http://127.0.0.1:8080",
        "--mesh-relay",
        "127.0.0.1:9000",
        "--mesh-stun",
        "203.0.113.10:3478",
    ];
    let cases: [(&str, Vec<&str>, &[&str]); 5] = [
        ("console only", console.to_vec(), &["url", "token_file"]),
        (
            "mesh only",
            mesh.to_vec(),
            &["mesh_broker", "mesh_relay", "mesh_stun"],
        ),
        (
            "console and mesh",
            console.iter().chain(mesh.iter()).copied().collect(),
            &[
                "url",
                "token_file",
                "mesh_broker",
                "mesh_relay",
                "mesh_stun",
            ],
        ),
        (
            "broker without relay",
            vec!["--mesh-broker", "http://127.0.0.1:8080"],
            &["mesh_broker"],
        ),
        (
            "broker and reflector without relay",
            vec![
                "--mesh-broker",
                "http://127.0.0.1:8080",
                "--mesh-stun",
                "203.0.113.10:3478",
            ],
            &["mesh_broker", "mesh_stun"],
        ),
    ];

    for (label, args, expected) in cases {
        let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
        let (rest, link) = split_console_args(&args).expect(label);
        assert!(rest.is_empty(), "{label}: the launcher owns these flags");
        let link = link.unwrap_or_else(|| panic!("{label}: a named fact makes a link"));

        let tmp = TempDir::new(&format!("link-{}", label.replace(' ', "-")));
        let data = tmp.path().join("data");
        write_console_link(&data, &link).expect(label);
        let written = fs::read_to_string(console_link(&data)).expect(label);
        let parsed: serde_json::Value = serde_json::from_str(&written).expect(label);

        let mut keys: Vec<&str> = parsed
            .as_object()
            .expect(label)
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(
            keys, expected,
            "{label}: absent facts are omitted: {written}"
        );
    }
}

#[test]
fn the_console_link_is_written_beside_the_install_token() {
    let tmp = TempDir::new("console-link");
    let data = tmp.path().join("data");
    let link = ConsoleLink {
        url: Some("https://console.example.test".to_string()),
        token_file: Some(data.join("console-token.json")),
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: None,
        files_shared_root: None,
    };

    write_console_link(&data, &link).expect("the console link is writable");

    let path = console_link(&data);
    let written = fs::read_to_string(&path).expect("the console link is readable");
    let parsed: serde_json::Value =
        serde_json::from_str(&written).expect("the console link is JSON");
    assert_eq!(parsed["url"], "https://console.example.test");
    assert_eq!(
        parsed["token_file"],
        serde_json::json!(link
            .token_file
            .as_deref()
            .expect("the fixture names a token file")
            .to_string_lossy()),
        "the file names the token file the console registration was written to"
    );
    assert!(
        parsed.get("mesh_broker").is_none()
            && parsed.get("mesh_relay").is_none()
            && parsed.get("mesh_stun").is_none(),
        "an install with no mesh writes no mesh fact at all, not null: {written}"
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .expect("the link's metadata")
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o777,
            0o600,
            "the console token path is a credential; the link must be owner-only"
        );
    }
}

#[test]
fn a_foreign_registration_names_its_service_for_the_dispatcher() {
    // A service created by `sc.exe` under another name must appear in the dispatcher's table by
    // that name, or StartServiceCtrlDispatcher refuses the start with ERROR_SERVICE_NOT_IN_EXE.
    let args = vec![
        "--service-name".to_string(),
        "SummriseDeviceTest".to_string(),
        "--install".to_string(),
        r"C:\Summrise".to_string(),
        "--data".to_string(),
        r"C:\Summrise\data".to_string(),
        "--port".to_string(),
        "19002".to_string(),
    ];
    let (name, flags) = parse_service_args(&args, "SummriseLaunch").unwrap();
    assert_eq!(name, "SummriseDeviceTest");
    assert_eq!(
        flags,
        vec![
            "--install".to_string(),
            r"C:\Summrise".to_string(),
            "--data".to_string(),
            r"C:\Summrise\data".to_string(),
            "--port".to_string(),
            "19002".to_string(),
        ]
    );
    // And the flags that remain are the ones parse_config accepts.
    let config = parse_config(&flags, Path::new("/opt/Summrise"), None).unwrap();
    assert_eq!(config.install, Path::new(r"C:\Summrise"));
    assert_eq!(config.port, 19002);
}

#[test]
fn a_service_name_flag_without_a_value_is_an_error() {
    let args = vec!["--service-name".to_string()];
    assert!(parse_service_args(&args, "SummriseLaunch").is_err());
}

/// A valid state document carrying exactly one rolled-back artifact.
fn state_document_with_rolled_back(sha256: &str, version: &str, at_ms: u64) -> String {
    json!({
        "schema": 1,
        "install": {
            "dir": r"C:\Summrise",
            "version": "1.0.0",
            "channel": "stable",
        },
        "baseline": {
            "version": "1.0.0",
            "sha256": "0".repeat(64),
            "exe": r"C:\Summrise\baseline\current\summrise-device.exe",
        },
        "service": {
            "state": "stopped",
            "pid": 0,
            "startedAt": "2023-11-14T22:13:20Z",
        },
        "lastVerdict": {
            "ts": "2023-11-14T22:13:20Z",
            "outcome": "needs_attention",
            "detail": "rolled back from 2.0.3",
        },
        "sessions": [],
        "update": {"phase": "idle", "to": null},
        "rolledBack": [{
            "sha256": sha256,
            "version": version,
            "atMs": at_ms,
        }],
    })
    .to_string()
}

#[test]
fn the_launcher_reads_the_rollback_memory_from_the_state_document() {
    let tmp = TempDir::new("rollback-memory");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");
    let sha256 = "ab".repeat(32);
    fs::write(
        data.join(STATE_FILE),
        state_document_with_rolled_back(&sha256, "2.0.3", 1_700_000_000_000),
    )
    .expect("the fixture state is writable");

    let found = remembered_rollback(&data, &sha256.to_ascii_uppercase())
        .expect("the state document is readable")
        .expect("the digest is in the memory");
    assert_eq!(found.sha256, sha256);
    assert_eq!(found.version, "2.0.3");
    assert_eq!(found.at_ms, 1_700_000_000_000);
    assert_eq!(
        remembered_rollback(&data, &"cd".repeat(32)).expect("the state is readable"),
        None,
        "a digest the device did not roll back is not remembered"
    );
}

#[test]
fn a_missing_state_document_is_reported_not_treated_as_an_empty_memory() {
    let tmp = TempDir::new("rollback-missing");
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).expect("create the data directory");

    let error = remembered_rollback(&data, &"ab".repeat(32))
        .expect_err("a missing state document is not an empty rollback list");
    assert!(
        error.contains(STATE_FILE) && error.contains(&data.display().to_string()),
        "the refusal names the document and the directory: {error}"
    );
}

#[test]
fn the_operator_override_is_appended_to_the_audit_log() {
    let tmp = TempDir::new("operator-audit");
    let data = tmp.path().join("data");
    let sha256 = "ef".repeat(32);

    append_operator_rollback_event(&data, "2.0.3", &sha256, 1_700_000_000_000)
        .expect("the audit log is writable");

    let text = fs::read_to_string(data.join("events.jsonl")).expect("the audit line is on disk");
    let line: serde_json::Value =
        serde_json::from_str(text.lines().next().expect("the audit line exists"))
            .expect("the audit line is JSON");
    assert_eq!(line["event"], "operator_apply_rolled_back");
    assert_eq!(line["version"], "2.0.3");
    assert_eq!(line["sha256"], json!(sha256));
    assert_eq!(line["rolled_back_at_ms"], 1_700_000_000_000u64);
    assert!(
        line["ts_ms"].as_u64().is_some_and(|ts| ts > 0),
        "the audit line carries when the operator overrode the memory: {line}"
    );
}

#[test]
fn a_service_name_that_would_swallow_the_next_flag_is_an_error() {
    // `--service-name --install …` must not name the service `--install` and then lose the
    // install directory; the flag's value is a name, not a flag.
    let args = vec!["--service-name".to_string(), "--install".to_string()];
    assert!(parse_service_args(&args, "SummriseLaunch").is_err());
    let empty = vec!["--service-name".to_string(), String::new()];
    assert!(parse_service_args(&empty, "SummriseLaunch").is_err());
}

#[test]
fn an_installer_upgrade_replaces_the_generation_and_keeps_the_old_one_as_previous() {
    let tmp = TempDir::new("ensure-replace");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"the app bytes").unwrap();
    let first = tmp.path().join("seed-1.json");
    save_sidecar(
        &first,
        &sidecar_for("0.1.0", b"the app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&first), &test_pubkey_hex(), false)
        .expect("the first install seeds");
    assert_eq!(outcome, BaselineInstall::Seeded);

    // The installer wrote a new sidecar for the same bytes and asked for a replacement.
    let second = tmp.path().join("seed-2.json");
    save_sidecar(
        &second,
        &sidecar_for("0.2.0", b"the app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&second), &test_pubkey_hex(), true)
        .expect("an installer upgrade replaces the generation");
    assert_eq!(outcome, BaselineInstall::Replaced);

    let current = load_sidecar(&generation_sidecar(&install, CURRENT_DIR)).unwrap();
    assert_eq!(
        current.version, "0.2.0",
        "current is the version just installed"
    );
    let previous = load_sidecar(&generation_sidecar(&install, PREVIOUS_DIR))
        .expect("the replaced generation is kept as previous, so a rollback has a target");
    assert_eq!(previous.version, "0.1.0");
}

#[test]
fn a_replace_without_a_signed_sidecar_is_refused() {
    let tmp = TempDir::new("ensure-replace-refused");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"the app bytes").unwrap();
    let error = ensure_baseline(&install, None, &test_pubkey_hex(), true)
        .expect_err("a replacement needs the sidecar that names the new generation");
    assert!(error.contains("--replace-baseline"), "{error}");
}

#[test]
fn a_replace_on_a_fresh_tree_is_a_seed_not_a_replacement() {
    let tmp = TempDir::new("ensure-replace-fresh");
    let install = install_dir(&tmp, "install");
    fs::write(app_exe(&install), b"fresh app bytes").unwrap();
    let seed = tmp.path().join("seed.json");
    save_sidecar(
        &seed,
        &sidecar_for("1.0.0", b"fresh app bytes", &signing_key()),
    )
    .unwrap();
    let outcome = ensure_baseline(&install, Some(&seed), &test_pubkey_hex(), true)
        .expect("a fresh tree with the installer's pair seeds");
    assert_eq!(
        outcome,
        BaselineInstall::Seeded,
        "there was no generation to replace, so the log must not claim one was rotated"
    );
    assert!(
        !generation_dir(&install, PREVIOUS_DIR).exists(),
        "a fresh install leaves no previous generation behind"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// Versioned directories and the current pointer (2026-11-05 design)
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// A version directory as `--install-version` leaves it: the app binary beside its sidecar.
fn write_version(install: &Path, name: &str, bytes: &[u8]) -> Version {
    let dir = version_dir(install, name);
    fs::create_dir_all(&dir).expect("create version dir");
    fs::write(version_exe(install, name), bytes).expect("write version exe");
    let sidecar = sidecar_for(name, bytes, &signing_key());
    save_sidecar(&version_sidecar(install, name), &sidecar).expect("write version sidecar");
    Version {
        name: name.to_string(),
        dir,
        exe: version_exe(install, name),
        sidecar_path: version_sidecar(install, name),
        sidecar,
    }
}

/// A candidate pair outside the install, as the stager leaves it for `--apply`.
fn stage_candidate(tmp: &TempDir, name: &str, bytes: &[u8]) -> (PathBuf, PathBuf, StagedPair) {
    let dir = tmp.path().join("staged").join(name);
    fs::create_dir_all(&dir).expect("create staged dir");
    let exe = dir.join(APP_EXE);
    fs::write(&exe, bytes).expect("write staged exe");
    let sidecar = sidecar_for(name, bytes, &signing_key());
    let sidecar_path = dir.join(VERSION_SIDECAR);
    save_sidecar(&sidecar_path, &sidecar).expect("write staged sidecar");
    let pair = validate_staged_pair(&exe, &sidecar_path, &test_pubkey_hex())
        .expect("the test candidate verifies");
    (exe, sidecar_path, pair)
}

struct Probe(Result<(), String>);

impl VersionProbe for Probe {
    fn probe(&self, _config: &Config, _version: &Version) -> Result<(), String> {
        match &self.0 {
            Ok(()) => Ok(()),
            Err(reason) => Err(reason.clone()),
        }
    }
}

fn config_for(install: &Path) -> Config {
    Config {
        install: install.to_path_buf(),
        data: install.join("data"),
        port: 7_737,
    }
}

#[test]
fn a_pointer_naming_a_version_directory_makes_that_directory_the_app() {
    let tmp = TempDir::new("pointer-locate");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.274", b"the 0.3.274 build");

    for spelled in ["versions/0.3.274\n", "0.3.274\n", "versions\\0.3.274\r\n"] {
        fs::write(current_pointer(&install), spelled).expect("write the pointer");
        let app = locate_app(&install).expect("the pointer resolves");
        assert_eq!(
            app.exe(),
            version_exe(&install, "0.3.274"),
            "{spelled:?} must name versions/0.3.274"
        );
        assert_eq!(app.sidecar().version, "0.3.274");
        assert!(!app.is_legacy());
    }
}

#[test]
fn a_missing_pointer_falls_back_to_the_flat_app() {
    let tmp = TempDir::new("pointer-legacy");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "0.3.271", b"legacy bytes");
    fs::write(app_exe(&install), b"legacy bytes").expect("copy the flat app");
    assert!(
        !current_pointer(&install).exists(),
        "an un-migrated install has no pointer"
    );

    let app = locate_app(&install).expect("the legacy install still resolves");
    assert_eq!(app.exe(), app_exe(&install));
    assert_eq!(app.sidecar().version, "0.3.271");
    assert!(app.is_legacy());
}

#[test]
fn a_pointer_naming_a_missing_version_directory_is_refused_not_silently_ignored() {
    let tmp = TempDir::new("pointer-missing-version");
    let install = install_dir(&tmp, "install");
    fs::write(current_pointer(&install), "0.3.274\n").expect("write the pointer");
    fs::write(app_exe(&install), b"a stale flat app").expect("copy the flat app");

    let error = locate_app(&install).expect_err("a named but missing version is not the flat app");
    assert!(error.contains("0.3.274"), "{error}");
    assert!(
        error.contains("missing") || error.contains("version directory"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn a_version_directory_that_is_a_symlink_is_refused() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new("pointer-symlink");
    let install = install_dir(&tmp, "install");
    let real = tmp.path().join("real-version");
    fs::create_dir_all(&real).expect("the real version directory");
    fs::write(real.join(APP_EXE), b"redirected bytes").expect("the real exe");
    save_sidecar(
        &real.join(VERSION_SIDECAR),
        &sidecar_for("0.3.274", b"redirected bytes", &signing_key()),
    )
    .expect("the real sidecar");
    fs::create_dir_all(versions_dir(&install)).expect("versions dir");
    symlink(&real, version_dir(&install, "0.3.274")).expect("the link");
    fs::write(current_pointer(&install), "0.3.274\n").expect("the pointer");

    let error = locate_app(&install).expect_err("a linked version directory is not a version");
    assert!(error.contains("symbolic link"), "{error}");
}

#[test]
fn a_pointer_that_escapes_the_versions_directory_is_refused() {
    let tmp = TempDir::new("pointer-escape");
    let install = install_dir(&tmp, "install");
    for spelled in [
        "../outside\n",
        "versions/../outside\n",
        "/etc/passwd\n",
        "\n",
    ] {
        fs::write(current_pointer(&install), spelled).expect("write the pointer");
        let error = locate_app(&install).expect_err("an escaping pointer is unusable");
        assert!(
            error.contains("current.txt"),
            "{spelled:?} must be refused as a pointer: {error}"
        );
    }
}

#[test]
fn existing_version_preflight_conflicting_sidecar_preserves_correct_retry() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("a refused sidecar must not reach the probe");
        }
    }
    struct CompleteProbe(std::cell::Cell<u32>);
    impl VersionProbe for CompleteProbe {
        fn probe(&self, _: &Config, version: &Version) -> Result<(), String> {
            assert_eq!(fs::read(&version.exe).unwrap(), b"original build");
            let sidecar = load_sidecar(&version.sidecar_path).unwrap();
            assert_eq!(sidecar.version, "0.3.274");
            assert_eq!(sidecar.sha256, sha256_bytes(b"original build"));
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }

    let tmp = TempDir::new("existing-preflight-conflict");
    let original = TempDir::new("existing-preflight-original");
    let candidate = TempDir::new("existing-preflight-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (a_exe, a_sidecar, pair_a) = stage_candidate(&original, "0.3.274", b"original build");
    let (b_exe, b_sidecar, pair_b) = stage_candidate(&candidate, "0.3.274", b"different build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    fs::copy(&a_sidecar, &target_sidecar).unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        a_exe,
        a_sidecar,
        b_exe,
        b_sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let entries = || {
        let mut names: Vec<_> = fs::read_dir(&target)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before_entries = entries();

    let error = install_version(&config, "0.3.274", &pair_b, &NoProbe)
        .expect_err("a different signed sidecar must be refused");
    assert!(error.contains("different sidecar"), "{error}");
    assert!(
        !version_exe(&install, "0.3.274").exists(),
        "sidecar refusal must preserve executable absence for a correct retry"
    );
    assert_eq!(entries(), before_entries);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }

    let probe = CompleteProbe(std::cell::Cell::new(0));
    let version = prepare_version(&config, "0.3.274", &pair_a, &probe)
        .expect("the original pair must repair the partial install without manual cleanup");
    assert_eq!(version.name, "0.3.274");
    assert_eq!(probe.0.get(), 1);
    let mut expected: Vec<std::ffi::OsString> = vec![APP_EXE.into(), VERSION_SIDECAR.into()];
    expected.sort();
    assert_eq!(entries(), expected);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

#[test]
fn existing_version_preflight_malformed_sidecar_preserves_state() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("malformed metadata must not reach the probe");
        }
    }
    let tmp = TempDir::new("existing-preflight-malformed");
    let candidate = TempDir::new("existing-preflight-malformed-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    fs::write(&target_sidecar, b"{not-json").unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        exe,
        sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let entries = || {
        let mut names: Vec<_> = fs::read_dir(&target)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before_entries = entries();

    for _ in 0..2 {
        let error = install_version(&config, "0.3.274", &pair, &NoProbe)
            .expect_err("malformed metadata remains an error on retry");
        assert!(
            error.contains("existing sidecar") && error.contains("unusable"),
            "{error}"
        );
        assert!(
            !version_exe(&install, "0.3.274").exists(),
            "malformed-sidecar refusal must preserve executable absence"
        );
        assert_eq!(entries(), before_entries);
        for (path, bytes) in &sentinels {
            assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
        }
    }
}

#[test]
fn existing_version_preflight_version_only_conflict_preserves_state() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("a version-only metadata conflict must not reach the probe");
        }
    }
    let tmp = TempDir::new("existing-preflight-version-only");
    let candidate = TempDir::new("existing-preflight-version-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
    let target = version_dir(&install, "0.3.274");
    fs::create_dir_all(&target).unwrap();
    let target_sidecar = version_sidecar(&install, "0.3.274");
    save_sidecar(
        &target_sidecar,
        &sidecar_for("0.3.273", b"original build", &signing_key()),
    )
    .unwrap();
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        current_pointer(&install),
        previous_pointer(&install),
        data,
        target_sidecar,
        exe,
        sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let error = prepare_version(&config, "0.3.274", &pair, &NoProbe)
        .expect_err("equal digests do not permit different sidecar versions");
    assert!(error.contains("different sidecar"), "{error}");
    assert!(!version_exe(&install, "0.3.274").exists());
    let names: Vec<_> = fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from(VERSION_SIDECAR)]);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

#[test]
fn existing_version_preflight_compatible_partial_repairs_are_idempotent() {
    struct CompleteProbe(std::cell::Cell<u32>);
    impl VersionProbe for CompleteProbe {
        fn probe(&self, config: &Config, version: &Version) -> Result<(), String> {
            assert_eq!(fs::read(&version.exe).unwrap(), b"original build");
            let sidecar = load_sidecar(&version.sidecar_path).unwrap();
            assert_eq!(sidecar.version, "0.3.274");
            assert_eq!(sidecar.sha256, sha256_bytes(b"original build"));
            assert_eq!(
                fs::read(current_pointer(&config.install)).unwrap(),
                b"versions/0.3.271\r\n"
            );
            assert_eq!(
                fs::read(previous_pointer(&config.install)).unwrap(),
                b"0.3.270\n"
            );
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }
    for (has_exe, has_sidecar) in [(false, true), (true, false), (false, false), (true, true)] {
        let tmp = TempDir::new("existing-preflight-compatible");
        let candidate = TempDir::new("existing-preflight-compatible-candidate");
        let install = install_dir(&tmp, "install");
        let old = write_version(&install, "0.3.271", b"running build");
        let previous = write_version(&install, "0.3.270", b"rollback build");
        let config = config_for(&install);
        fs::create_dir_all(&config.data).unwrap();
        let data = config.data.join("live.bin");
        fs::write(&data, b"live data\0sentinel").unwrap();
        fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
        fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
        let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
        let target = version_dir(&install, "0.3.274");
        fs::create_dir_all(&target).unwrap();
        let target_exe = version_exe(&install, "0.3.274");
        let target_sidecar = version_sidecar(&install, "0.3.274");
        let mut paths = vec![
            old.exe,
            old.sidecar_path,
            previous.exe,
            previous.sidecar_path,
            current_pointer(&install),
            previous_pointer(&install),
            data,
            exe.clone(),
            sidecar.clone(),
        ];
        if has_exe {
            fs::copy(&exe, &target_exe).unwrap();
            paths.push(target_exe.clone());
        }
        if has_sidecar {
            // Extra JSON whitespace is valid and must survive compatible preparation byte-for-byte.
            let mut bytes = fs::read(&sidecar).unwrap();
            bytes.extend_from_slice(b"\n \t");
            fs::write(&target_sidecar, bytes).unwrap();
            paths.push(target_sidecar.clone());
        }
        let sentinels: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let bytes = fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        let probe = CompleteProbe(std::cell::Cell::new(0));
        let mut completed = None;
        for call in 1..=2 {
            let version = prepare_version(&config, "0.3.274", &pair, &probe)
                .expect("compatible existing components remain repairable");
            assert_eq!(version.name, "0.3.274");
            assert_eq!(probe.0.get(), call);
            let bytes = (
                fs::read(&target_exe).unwrap(),
                fs::read(&target_sidecar).unwrap(),
            );
            if let Some(before) = &completed {
                assert_eq!(&bytes, before, "repeated prepare must be idempotent");
            }
            completed = Some(bytes);
            let mut names: Vec<_> = fs::read_dir(&target)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            let mut expected: Vec<std::ffi::OsString> =
                vec![APP_EXE.into(), VERSION_SIDECAR.into()];
            expected.sort();
            assert_eq!(names, expected, "only the completed pair may remain");
            for (path, bytes) in &sentinels {
                assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
            }
        }
    }
}

#[test]
fn existing_version_preflight_complete_conflict_preserves_running_bytes() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("conflicting selected bytes must not reach the probe");
        }
    }
    for has_sidecar in [true, false] {
        let tmp = TempDir::new("existing-preflight-selected-conflict");
        let candidate = TempDir::new("existing-preflight-selected-candidate");
        let install = install_dir(&tmp, "install");
        let old = write_version(&install, "0.3.271", b"older build");
        let previous = write_version(&install, "0.3.270", b"rollback build");
        let config = config_for(&install);
        fs::create_dir_all(&config.data).unwrap();
        let data = config.data.join("live.bin");
        fs::write(&data, b"live data\0sentinel").unwrap();
        fs::write(current_pointer(&install), b"versions/0.3.274\r\n").unwrap();
        fs::write(previous_pointer(&install), b"0.3.271\n").unwrap();
        let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"different build");
        let target = version_dir(&install, "0.3.274");
        fs::create_dir_all(&target).unwrap();
        let target_exe = version_exe(&install, "0.3.274");
        fs::write(&target_exe, b"original build").unwrap();
        let target_sidecar = version_sidecar(&install, "0.3.274");
        let mut paths = vec![
            old.exe,
            old.sidecar_path,
            previous.exe,
            previous.sidecar_path,
            current_pointer(&install),
            previous_pointer(&install),
            data,
            exe,
            sidecar,
            target_exe,
        ];
        if has_sidecar {
            save_sidecar(
                &target_sidecar,
                &sidecar_for("0.3.274", b"original build", &signing_key()),
            )
            .unwrap();
            paths.push(target_sidecar.clone());
        }
        let sentinels: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let bytes = fs::read(&path).unwrap();
                (path, bytes)
            })
            .collect();
        let entries = || {
            let mut names: Vec<_> = fs::read_dir(&target)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let before_entries = entries();
        let error = install_version(&config, "0.3.274", &pair, &NoProbe)
            .expect_err("selected executable bytes must never be overwritten");
        assert!(error.contains("different bytes"), "{error}");
        assert_eq!(target_sidecar.exists(), has_sidecar);
        assert_eq!(entries(), before_entries);
        for (path, bytes) in &sentinels {
            assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
        }
    }
}

#[test]
fn existing_version_preflight_compatible_reinstall_keeps_previous() {
    struct CompleteProbe(std::cell::Cell<u32>);
    impl VersionProbe for CompleteProbe {
        fn probe(&self, _: &Config, version: &Version) -> Result<(), String> {
            assert_eq!(fs::read(&version.exe).unwrap(), b"original build");
            let sidecar = load_sidecar(&version.sidecar_path).unwrap();
            assert_eq!(sidecar.version, "0.3.274");
            assert_eq!(sidecar.sha256, sha256_bytes(b"original build"));
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }
    let tmp = TempDir::new("existing-preflight-reinstall");
    let candidate = TempDir::new("existing-preflight-reinstall-candidate");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"running build");
    let previous = write_version(&install, "0.3.270", b"rollback build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let (exe, sidecar, pair) = stage_candidate(&candidate, "0.3.274", b"original build");
    let sentinels = [
        old.exe,
        old.sidecar_path,
        previous.exe,
        previous.sidecar_path,
        data,
        exe,
        sidecar,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let probe = CompleteProbe(std::cell::Cell::new(0));
    let mut completed = None;
    for call in 1..=2 {
        let installed = install_version(&config, "0.3.274", &pair, &probe)
            .expect("a compatible reinstall must keep its rollback target");
        assert_eq!(installed.previous.as_deref(), Some("0.3.271"));
        assert_eq!(probe.0.get(), call);
        assert_eq!(fs::read(current_pointer(&install)).unwrap(), b"0.3.274\n");
        assert_eq!(fs::read(previous_pointer(&install)).unwrap(), b"0.3.271\n");
        let bytes = (
            fs::read(&installed.version.exe).unwrap(),
            fs::read(&installed.version.sidecar_path).unwrap(),
        );
        if let Some(before) = &completed {
            assert_eq!(&bytes, before);
        }
        completed = Some(bytes);
        for (path, bytes) in &sentinels {
            assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
        }
    }
}

#[test]
fn a_failed_new_version_copy_leaves_no_published_directory() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("a failed copy must not reach the health probe");
        }
    }

    let tmp = TempDir::new("prepare-version-missing-source");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"the running build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    let (exe, sidecar_path, pair) = stage_candidate(&tmp, "0.3.274", b"candidate bytes");
    let sentinels = [
        old.exe.clone(),
        old.sidecar_path.clone(),
        current_pointer(&install),
        previous_pointer(&install),
        data,
        sidecar_path,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    fs::remove_file(&exe).unwrap();

    let error = prepare_version(&config, "0.3.274", &pair, &NoProbe)
        .expect_err("the validated source disappeared before copying");
    assert!(error.contains("copy"), "{error}");
    assert!(
        !version_dir(&install, "0.3.274").exists(),
        "a failed copy must not publish the final version directory"
    );
    let names: Vec<_> = fs::read_dir(versions_dir(&install))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("0.3.271")]);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }

    fs::write(&exe, b"candidate bytes").unwrap();
    let version = prepare_version(&config, "0.3.274", &pair, &Probe(Ok(())))
        .expect("restoring the source permits preparation of the same release");
    assert_eq!(version.name, "0.3.274");
    assert_eq!(fs::read(&version.exe).unwrap(), b"candidate bytes");
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

#[test]
fn a_changed_source_does_not_publish_a_new_version() {
    struct NoProbe;
    impl VersionProbe for NoProbe {
        fn probe(&self, _: &Config, _: &Version) -> Result<(), String> {
            panic!("changed candidate bytes must not reach the health probe");
        }
    }

    let tmp = TempDir::new("prepare-version-changed-source");
    let install = install_dir(&tmp, "install");
    let old = write_version(&install, "0.3.271", b"the running build");
    let config = config_for(&install);
    fs::create_dir_all(&config.data).unwrap();
    fs::write(current_pointer(&install), b"versions/0.3.271\r\n").unwrap();
    fs::write(previous_pointer(&install), b"0.3.270\n").unwrap();
    let data = config.data.join("live.bin");
    fs::write(&data, b"live data\0sentinel").unwrap();
    let (exe, sidecar_path, pair) = stage_candidate(&tmp, "0.3.274", b"candidate bytes");
    let sentinels = [
        old.exe.clone(),
        old.sidecar_path.clone(),
        current_pointer(&install),
        previous_pointer(&install),
        data,
        sidecar_path,
    ]
    .map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    fs::write(&exe, b"changed after validation").unwrap();

    let error = prepare_version(&config, "0.3.274", &pair, &NoProbe)
        .expect_err("the copied candidate must still match its validated digest");
    assert!(error.contains("copied version binary hashes"), "{error}");
    assert!(!version_dir(&install, "0.3.274").exists());
    let names: Vec<_> = fs::read_dir(versions_dir(&install))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [std::ffi::OsString::from("0.3.271")]);
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }

    fs::write(&exe, b"candidate bytes").unwrap();
    let version = prepare_version(&config, "0.3.274", &pair, &Probe(Ok(())))
        .expect("restoring the validated bytes permits preparation");
    assert_eq!(version.name, "0.3.274");
    assert_eq!(fs::read(&version.exe).unwrap(), b"candidate bytes");
    for (path, bytes) in &sentinels {
        assert_eq!(fs::read(path).unwrap(), *bytes, "{}", path.display());
    }
}

#[test]
fn a_candidate_that_fails_its_health_check_leaves_the_pointer_alone() {
    let tmp = TempDir::new("install-version-probe-fails");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the running build");
    write_current_pointer(&install, "0.3.271").expect("write the pointer");
    let (_exe, _sidecar, pair) = stage_candidate(&tmp, "0.3.274", b"the unproven build");

    let error = install_version(
        &config_for(&install),
        "0.3.274",
        &pair,
        &Probe(Err("it never answered".to_string())),
    )
    .expect_err("a candidate that cannot serve is not installed");
    assert!(error.contains("health"), "{error}");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.271".to_string()),
        "the pointer is untouched on a failed probe"
    );
}

#[test]
fn a_healthy_candidate_becomes_current_and_the_old_version_is_kept() {
    let tmp = TempDir::new("install-version-ok");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the running build");
    write_current_pointer(&install, "0.3.271").expect("write the pointer");
    let (_exe, _sidecar, pair) = stage_candidate(&tmp, "0.3.274", b"the proven build");

    let installed = install_version(&config_for(&install), "0.3.274", &pair, &Probe(Ok(())))
        .expect("a healthy candidate is installed");
    assert_eq!(installed.version.name, "0.3.274");
    assert_eq!(installed.previous.as_deref(), Some("0.3.271"));
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.274".to_string())
    );
    assert_eq!(
        read_previous_pointer(&install),
        Pointer::Version("0.3.271".to_string()),
        "the pointer to the version that was current before the update"
    );
    assert_eq!(
        fs::read(version_exe(&install, "0.3.274")).expect("the installed exe"),
        b"the proven build"
    );
    assert!(
        version_exe(&install, "0.3.271").exists(),
        "the previous version stays on disk for the rollback"
    );
}

#[test]
fn installing_the_same_name_never_overwrites_a_version_directory() {
    let tmp = TempDir::new("install-version-collision");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.274", b"the running build");
    write_current_pointer(&install, "0.3.274").expect("write the pointer");
    let (_exe, _sidecar, pair) = stage_candidate(&tmp, "0.3.274", b"different bytes");

    let error = install_version(&config_for(&install), "0.3.274", &pair, &Probe(Ok(())))
        .expect_err("an existing version directory is immutable");
    assert!(error.contains("already"), "{error}");
    assert_eq!(
        fs::read(version_exe(&install, "0.3.274")).expect("the running exe"),
        b"the running build"
    );
}

/// The OS effects of "install, then hand the process over": counts the restart, records what
/// `current.txt` named when the restart was requested, and returns the health verdict the
/// restarted process gave.
struct RestartingOwner {
    install: PathBuf,
    health: Result<(), String>,
    restarts: std::cell::Cell<u32>,
    health_checks: std::cell::Cell<u32>,
    pointer_at_restart: RefCell<Option<(Pointer, Pointer)>>,
}

impl RestartingOwner {
    fn new(install: &Path, health: Result<(), String>) -> RestartingOwner {
        RestartingOwner {
            install: install.to_path_buf(),
            health,
            restarts: std::cell::Cell::new(0),
            health_checks: std::cell::Cell::new(0),
            pointer_at_restart: RefCell::new(None),
        }
    }
}

impl MigrationHost for RestartingOwner {
    fn restart(&self, _config: &Config) -> Result<u32, String> {
        self.restarts.set(self.restarts.get() + 1);
        *self.pointer_at_restart.borrow_mut() = Some((
            read_current_pointer(&self.install),
            read_previous_pointer(&self.install),
        ));
        Ok(4_242)
    }

    fn require_healthy(&self, _config: &Config, version: &str, pid: u32) -> Result<(), String> {
        self.health_checks.set(self.health_checks.get() + 1);
        assert_eq!(
            pid, 4_242,
            "health is asked about the process the restart started"
        );
        assert_eq!(
            version, "0.3.274",
            "health is asked about the version installed"
        );
        self.health.clone()
    }
}

#[test]
fn the_restart_after_an_install_boots_the_version_the_pointer_names() {
    let tmp = TempDir::new("install-version-restart");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the running build");
    write_current_pointer(&install, "0.3.271").expect("write the pointer");
    let (_exe, _sidecar, pair) = stage_candidate(&tmp, "0.3.274", b"the proven build");
    let owner = RestartingOwner::new(&install, Ok(()));

    let installed = install_version_and_restart(
        &config_for(&install),
        "0.3.274",
        &pair,
        &Probe(Ok(())),
        &owner,
    )
    .expect("a proven candidate the restarted process reports is installed");

    assert_eq!(installed.previous.as_deref(), Some("0.3.271"));
    assert_eq!(
        owner.restarts.get(),
        1,
        "the owner is restarted exactly once"
    );
    assert_eq!(
        owner.health_checks.get(),
        1,
        "the restarted process is required to answer"
    );
    let (current, previous) = owner
        .pointer_at_restart
        .borrow()
        .clone()
        .expect("the restart happened");
    assert_eq!(
        current,
        Pointer::Version("0.3.274".to_string()),
        "the pointer moves before the restart, so the restart boots the new version"
    );
    assert_eq!(previous, Pointer::Version("0.3.271".to_string()));
}

#[test]
fn a_restart_that_reports_the_old_version_is_a_failure_and_the_commit_is_left_for_rollback() {
    let tmp = TempDir::new("install-version-restart-old");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the running build");
    write_current_pointer(&install, "0.3.271").expect("write the pointer");
    let (_exe, _sidecar, pair) = stage_candidate(&tmp, "0.3.274", b"the proven build");
    let owner = RestartingOwner::new(
        &install,
        Err("the restarted app reports 0.3.271, not 0.3.274".to_string()),
    );

    let error = install_version_and_restart(
        &config_for(&install),
        "0.3.274",
        &pair,
        &Probe(Ok(())),
        &owner,
    )
    .expect_err("a service that still reports the old version is not a successful install");

    assert!(error.contains("0.3.271"), "{error}");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.274".to_string()),
        "the commit is left where it was: the operator's rollback is one pointer write"
    );
    assert_eq!(
        read_previous_pointer(&install),
        Pointer::Version("0.3.271".to_string()),
        "previous.txt still names the version that was running"
    );
    assert!(
        version_exe(&install, "0.3.271").is_file(),
        "the old version stays on disk for that rollback"
    );
    assert_eq!(
        owner.restarts.get(),
        1,
        "the failed restart is not repeated behind the operator's back"
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// The candidate probe and the files the running app owns (2026-11-05)
// ─────────────────────────────────────────────────────────────────────────────────────────────

fn entry_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("the directory is readable")
        .map(|entry| {
            entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// A candidate host that behaves like the real app for the one thing the probe needs: it writes
/// its own lock/pid/port into the probe directory and answers `/api/health` twice.
struct RecordingCandidate {
    pid: u32,
    seen_at_start: RefCell<Option<Vec<String>>>,
    seen_at_stop: RefCell<Option<Vec<String>>>,
    server: RefCell<Option<std::thread::JoinHandle<()>>>,
}

impl RecordingCandidate {
    fn new(pid: u32) -> RecordingCandidate {
        RecordingCandidate {
            pid,
            seen_at_start: RefCell::new(None),
            seen_at_stop: RefCell::new(None),
            server: RefCell::new(None),
        }
    }
}

impl CandidateHost for RecordingCandidate {
    fn start(&self, config: &Config, version: &Version) -> Result<u32, String> {
        *self.seen_at_start.borrow_mut() = Some(entry_names(&config.data));
        // The real candidate creates these itself; the probe directory must be empty of the
        // live app's copies so there is nothing stale to inherit.
        fs::write(config.data.join("device.lock"), "the candidate's own lock")
            .map_err(|error| format!("the fake candidate cannot take its lock: {error}"))?;
        fs::write(config.data.join("device.pid"), self.pid.to_string())
            .map_err(|error| format!("the fake candidate cannot record its pid: {error}"))?;
        fs::write(config.data.join("device.port"), config.port.to_string())
            .map_err(|error| format!("the fake candidate cannot record its port: {error}"))?;
        let listener = TcpListener::bind(("127.0.0.1", config.port))
            .map_err(|error| format!("the fake candidate cannot bind: {error}"))?;
        let version = version.sidecar.version.clone();
        let pid = self.pid;
        *self.server.borrow_mut() = Some(std::thread::spawn(move || {
            for _ in 0..HEALTH_CONSECUTIVE_PROBES {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(health_response(&version, pid).as_bytes());
            }
        }));
        Ok(pid)
    }

    fn stop(&self, config: &Config, _pid: u32) {
        *self.seen_at_stop.borrow_mut() = Some(entry_names(&config.data));
        if let Some(server) = self.server.borrow_mut().take() {
            let _ = server.join();
        }
    }
}

#[test]
fn the_probe_copy_skips_exactly_the_running_apps_files() {
    let tmp = TempDir::new("probe-copy");
    let live = tmp.path().join("data");
    fs::create_dir_all(live.join("workspace")).expect("the live data directory");
    for owned in RUNNING_APP_FILES {
        fs::write(live.join(owned), owned).expect("the running app's file");
    }
    fs::write(live.join("state.json"), b"{}").expect("the state document");
    fs::write(live.join("token"), b"the install token").expect("the token");
    fs::write(
        live.join("workspace").join("device.lock"),
        b"a plugin's file",
    )
    .expect("a nested file with an owned name");

    let probe = tmp.path().join("probe");
    copy_probe_data(&live, &probe).expect("a live data directory copies");

    assert_eq!(
        entry_names(&probe),
        vec![
            "state.json".to_string(),
            "token".to_string(),
            "workspace".to_string()
        ],
        "only the app-owned entries are left behind"
    );
    for owned in RUNNING_APP_FILES {
        assert!(
            !probe.join(owned).exists(),
            "{owned} was copied out of the live data directory"
        );
    }
    assert!(
        probe.join("workspace").join("device.lock").is_file(),
        "an owned name deeper in the tree belongs to a workspace, not to the app"
    );
    // The list is the one source of truth; these are the four names it must carry, read from
    // device/device/src/lock.rs, main.rs and restarts.rs.
    assert_eq!(
        RUNNING_APP_FILES,
        ["device.lock", "device.pid", "device.port", "restarts.jsonl"],
        "the excluded set is exactly the files the running app owns"
    );
}

#[test]
fn a_probe_succeeds_while_the_live_data_directory_is_locked() {
    let tmp = TempDir::new("probe-locked");
    let live = tmp.path().join("data");
    fs::create_dir_all(&live).expect("the live data directory");
    fs::write(live.join("state.json"), b"{}").expect("the state document");
    fs::write(live.join("token"), b"the install token").expect("the token");
    fs::write(live.join("restarts.jsonl"), b"{\"pid\":1}\n").expect("the boot journal");
    fs::write(live.join("device.pid"), "1\n").expect("the live pid");
    fs::write(live.join("device.port"), "7737\n").expect("the live port");
    let live_lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(live.join("device.lock"))
        .expect("the live lock file");
    live_lock.lock().expect("the live app holds its lock");

    let install = install_dir(&tmp, "install");
    let bytes = b"the candidate build";
    let version = Version {
        name: "0.3.276".to_string(),
        dir: version_dir(&install, "0.3.276"),
        exe: version_exe(&install, "0.3.276"),
        sidecar_path: version_sidecar(&install, "0.3.276"),
        sidecar: sidecar_for("0.3.276", bytes, &signing_key()),
    };
    let config = Config {
        install: install.clone(),
        data: live.clone(),
        port: 7_737,
    };
    let host = RecordingCandidate::new(4_321);

    probe_candidate(&config, &version, &host)
        .expect("a locked live device.lock must not stop the candidate probe");

    let seen = host
        .seen_at_start
        .borrow()
        .clone()
        .expect("the candidate was started");
    for owned in RUNNING_APP_FILES {
        assert!(
            !seen.iter().any(|name| name == owned),
            "the candidate inherited the live {owned}: {seen:?}"
        );
    }
    assert!(
        seen.iter().any(|name| name == "state.json"),
        "the candidate still gets the data it needs to serve: {seen:?}"
    );
    let stopped = host
        .seen_at_stop
        .borrow()
        .clone()
        .expect("the candidate was stopped");
    for own in ["device.lock", "device.pid", "device.port"] {
        assert!(
            stopped.iter().any(|name| name == own),
            "the candidate created its own {own}: {stopped:?}"
        );
    }
    assert!(
        !stopped.iter().any(|name| name == "restarts.jsonl"),
        "the candidate did not inherit the live boot journal: {stopped:?}"
    );
    let second = fs::File::open(live.join("device.lock")).expect("the live lock file opens");
    assert!(
        second.try_lock().is_err(),
        "the live lock is still held exclusively while the probe runs"
    );
}

#[test]
fn the_upgrade_mode_accepts_the_installers_launcher_signed_pair() {
    let tmp = TempDir::new("installer-signed-version");
    let staged = tmp.path().join("versions").join("0.3.276");
    fs::create_dir_all(&staged).expect("the staged version directory");
    let bytes = b"the installer's app";
    let exe = staged.join(APP_EXE);
    fs::write(&exe, bytes).expect("the staged app");
    let sidecar_path = staged.join(VERSION_SIDECAR);
    save_sidecar(
        &sidecar_path,
        &sidecar_for("0.3.276", bytes, &signing_key()),
    )
    .expect("the installer's sidecar");
    let pubkey = test_pubkey_hex();

    let pair = validate_install_version_with(&exe, &sidecar_path, &[&pubkey])
        .expect("the launcher key that signs the installer's pair is accepted");
    assert_eq!(pair.sidecar.version, "0.3.276");

    // A pair signed by a key this build does not carry is still refused by name.
    let other = SigningKey::from_bytes(&[9u8; 32]);
    save_sidecar(&sidecar_path, &sidecar_for("0.3.276", bytes, &other)).expect("a foreign sidecar");
    let error = validate_install_version_with(&exe, &sidecar_path, &[&pubkey])
        .expect_err("a foreign signature is refused");
    assert!(error.contains("signature"), "{error}");
}

#[test]
fn a_pointer_write_is_a_temp_file_then_a_rename() {
    let tmp = TempDir::new("pointer-atomic");
    let install = install_dir(&tmp, "install");
    write_current_pointer(&install, "0.3.271").expect("write the old pointer");

    let staged = stage_current_pointer(&install, "0.3.274").expect("stage the new pointer");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.271".to_string()),
        "the staged write is not visible before its rename"
    );
    drop(staged); // the crash between the temp write and the rename

    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.271".to_string()),
        "a crash before the rename leaves the old pointer readable"
    );
    assert!(
        !fs::read_dir(&install).expect("the install").any(|entry| {
            entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .starts_with(".current.txt.")
        }),
        "the dropped stage removes its temporary file"
    );

    let staged = stage_current_pointer(&install, "0.3.274").expect("stage again");
    staged.commit().expect("commit the rename");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.274".to_string())
    );
}

#[test]
fn two_failed_starts_of_the_current_version_roll_the_pointer_back() {
    let tmp = TempDir::new("pointer-rollback");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the known-good build");
    write_version(&install, "0.3.274", b"the build that will not start");
    write_current_pointer(&install, "0.3.274").expect("write the pointer");
    write_previous_pointer(&install, "0.3.271").expect("write the previous pointer");

    let mut watch = StartWatch::new();
    assert!(watch
        .on_failed_start(&install)
        .expect("the first failure is not rollback-worthy")
        .is_none());
    assert_eq!(watch.failed_starts(), 1);
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.274".to_string()),
        "one failed start is not a pattern"
    );

    let rolled = watch
        .on_failed_start(&install)
        .expect("the second failure rolls back")
        .expect("a previous version was recorded");
    assert_eq!(rolled.from.as_deref(), Some("0.3.274"));
    assert_eq!(rolled.to, "0.3.271");
    assert_eq!(watch.failed_starts(), 0, "the rollback resets the count");
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.271".to_string())
    );
    assert_eq!(
        read_previous_pointer(&install),
        Pointer::Missing,
        "the previous pointer is consumed, so a second rollback cannot bounce back"
    );
}

#[test]
fn a_stable_start_forgets_the_failures_before_it() {
    let tmp = TempDir::new("pointer-stable");
    let install = install_dir(&tmp, "install");
    write_version(&install, "0.3.271", b"the known-good build");
    write_version(&install, "0.3.274", b"the current build");
    write_current_pointer(&install, "0.3.274").expect("write the pointer");
    write_previous_pointer(&install, "0.3.271").expect("write the previous pointer");

    let mut watch = StartWatch::new();
    watch.on_failed_start(&install).expect("recorded");
    watch.on_stable();
    assert_eq!(watch.failed_starts(), 0);
    assert!(
        watch.on_failed_start(&install).expect("recorded").is_none(),
        "a failure after a stable run is the first of a new run"
    );
    assert_eq!(
        read_current_pointer(&install),
        Pointer::Version("0.3.274".to_string())
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// The one-time migration from a flat install (2026-11-05 design)
// ─────────────────────────────────────────────────────────────────────────────────────────────

/// A pre-versioned install: the flat app the supervisor runs, beside the baseline generation
/// the launcher repairs it from. This is exactly the tree the installer leaves before the
/// migration step.
fn flat_install(tmp: &TempDir, version: &str, bytes: &[u8]) -> PathBuf {
    let install = install_dir(tmp, "install");
    fs::write(app_exe(&install), bytes).expect("write the flat app");
    write_generation(&install, Generation::Current, version, bytes);
    install
}

/// The OS effects of a migration, without an SCM: one restart counter and a health verdict.
struct MigrationProbe {
    healthy: bool,
    restarts: std::cell::Cell<u32>,
    health_checks: std::cell::Cell<u32>,
}

impl MigrationProbe {
    fn new(healthy: bool) -> MigrationProbe {
        MigrationProbe {
            healthy,
            restarts: std::cell::Cell::new(0),
            health_checks: std::cell::Cell::new(0),
        }
    }
}

impl MigrationHost for MigrationProbe {
    fn restart(&self, _config: &Config) -> Result<u32, String> {
        self.restarts.set(self.restarts.get() + 1);
        Ok(4_242)
    }

    fn require_healthy(&self, _config: &Config, _version: &str, pid: u32) -> Result<(), String> {
        self.health_checks.set(self.health_checks.get() + 1);
        assert_eq!(
            pid, 4_242,
            "health is asked about the process restart started"
        );
        if self.healthy {
            Ok(())
        } else {
            Err("the app did not answer /api/health twice".to_string())
        }
    }
}

#[test]
fn a_flat_install_migrates_into_a_version_directory_and_keeps_the_flat_fallback() {
    let tmp = TempDir::new("migrate-flat");
    let install = flat_install(&tmp, "0.3.274", b"the flat build");
    let host = MigrationProbe::new(true);

    let outcome = migrate_layout(
        &config_for(&install),
        None,
        &[test_pubkey_hex().as_str()],
        &host,
    )
    .expect("a flat install with a trusted baseline migrates");

    let version = match outcome {
        Migration::Migrated { version } => version,
        other => panic!("expected Migrated, got {other:?}"),
    };
    assert_eq!(version.name, "0.3.274");
    assert_eq!(
        fs::read(version_exe(&install, "0.3.274")).expect("the version exe"),
        b"the flat build"
    );
    assert_eq!(
        load_sidecar(&version_sidecar(&install, "0.3.274"))
            .expect("the version sidecar")
            .version,
        "0.3.274"
    );
    assert_eq!(
        fs::read_to_string(current_pointer(&install)).expect("the pointer"),
        "0.3.274\n",
        "the pointer names the directory, one line"
    );
    assert!(
        app_exe(&install).is_file(),
        "the flat exe stays as the one-release fallback"
    );
    assert!(
        generation_exe(&install, CURRENT_DIR).is_file(),
        "the baseline stays as the fallback the flat app boots from"
    );
    assert!(
        !previous_pointer(&install).exists(),
        "the first migration has no previous version to record"
    );
    let leftovers: Vec<String> = fs::read_dir(versions_dir(&install))
        .expect("the versions directory")
        .map(|entry| {
            entry
                .expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with('.'))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the staging directory is renamed into place, not left behind: {leftovers:?}"
    );
    assert_eq!(host.restarts.get(), 1, "the owner restarted once");
    assert_eq!(host.health_checks.get(), 1, "health was required once");
}

#[test]
fn a_second_migration_is_a_no_op_and_leaves_the_pointer_alone() {
    let tmp = TempDir::new("migrate-twice");
    let install = flat_install(&tmp, "0.3.274", b"the flat build");
    let host = MigrationProbe::new(true);
    let config = config_for(&install);
    migrate_layout(&config, None, &[test_pubkey_hex().as_str()], &host)
        .expect("the first migration");
    let pointer_before = fs::read(current_pointer(&install)).expect("the pointer");
    let restarts_before = host.restarts.get();

    let second = migrate_layout(&config, None, &[test_pubkey_hex().as_str()], &host)
        .expect("a migrated install is not an error");

    assert!(
        matches!(second, Migration::AlreadyMigrated { .. }),
        "the second run must report that it did nothing: {second:?}"
    );
    assert_eq!(
        fs::read(current_pointer(&install)).expect("the pointer"),
        pointer_before,
        "an idempotent run does not rewrite or move the pointer"
    );
    assert_eq!(
        host.restarts.get(),
        restarts_before,
        "an idempotent run does not restart the service"
    );
}

#[test]
fn a_failed_health_check_removes_the_pointer_and_returns_to_the_flat_layout() {
    let tmp = TempDir::new("migrate-unhealthy");
    let install = flat_install(&tmp, "0.3.274", b"the flat build");
    let host = MigrationProbe::new(false);

    let error = migrate_layout(
        &config_for(&install),
        None,
        &[test_pubkey_hex().as_str()],
        &host,
    )
    .expect_err("a version that cannot serve must not stay current");

    assert!(error.contains("health"), "{error}");
    assert!(
        !current_pointer(&install).exists(),
        "the pointer is removed so the flat layout is in charge again"
    );
    assert_eq!(
        host.restarts.get(),
        2,
        "one restart into the version, one back into the flat layout"
    );
    assert!(
        app_exe(&install).is_file(),
        "the flat exe was never removed"
    );
    match locate_app(&install).expect("the flat install still resolves") {
        AppLocation::Legacy { exe, .. } => assert_eq!(exe, app_exe(&install)),
        other => panic!("expected the flat layout after the failure, got {other:?}"),
    }
}

#[test]
fn an_existing_version_directory_with_different_bytes_is_never_overwritten() {
    let tmp = TempDir::new("migrate-conflict");
    let install = flat_install(&tmp, "0.3.274", b"the flat build");
    let existing = write_version(&install, "0.3.274", b"a different build already installed");
    let sidecar_before = fs::read(&existing.sidecar_path).expect("the existing sidecar");
    let host = MigrationProbe::new(true);

    let error = migrate_layout(
        &config_for(&install),
        None,
        &[test_pubkey_hex().as_str()],
        &host,
    )
    .expect_err("a conflicting version directory is a refusal");

    assert!(
        error.contains("already") || error.contains("different"),
        "the reason names the conflict: {error}"
    );
    assert!(
        !current_pointer(&install).exists(),
        "a conflict must not write a pointer"
    );
    assert_eq!(
        fs::read(&existing.exe).expect("the existing version"),
        b"a different build already installed",
        "the existing version directory is untouched"
    );
    assert_eq!(
        fs::read(&existing.sidecar_path).expect("the existing sidecar"),
        sidecar_before,
        "the existing sidecar is untouched"
    );
    assert_eq!(host.restarts.get(), 0, "nothing was restarted");
}

#[test]
fn the_installers_sidecar_is_preferred_over_the_baseline_one() {
    let tmp = TempDir::new("migrate-sidecar");
    let install = flat_install(&tmp, "0.3.271", b"the flat build");
    let installer_sidecar = tmp.path().join("summrise-device.sidecar.json");
    save_sidecar(
        &installer_sidecar,
        &sidecar_for("0.3.274", b"the flat build", &signing_key()),
    )
    .expect("the installer's sidecar");
    let host = MigrationProbe::new(true);

    let outcome = migrate_layout(
        &config_for(&install),
        Some(&installer_sidecar),
        &[test_pubkey_hex().as_str()],
        &host,
    )
    .expect("the installer's sidecar names the version directory");

    let version = match outcome {
        Migration::Migrated { version } => version,
        other => panic!("expected Migrated, got {other:?}"),
    };
    assert_eq!(
        version.name, "0.3.274",
        "the installer's sidecar wins over baseline/current"
    );
    assert!(
        !version_dir(&install, "0.3.271").exists(),
        "the baseline's version is not the one that becomes current"
    );
    assert_eq!(
        fs::read_to_string(current_pointer(&install)).expect("the pointer"),
        "0.3.274\n"
    );
}
