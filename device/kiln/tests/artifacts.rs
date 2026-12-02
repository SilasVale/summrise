//! Tests for immutable artifact collection and SHA-256 manifests.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use serde_json::Value;
use sha2::{Digest, Sha256};
use summrise_kiln::artifacts::{
    artifacts_dir, collect_artifacts, collect_artifacts_into, read_manifest as api_read_manifest,
    set_store_root, ArtifactEntry, ArtifactError, ArtifactManifest,
};
use summrise_kiln::{JobRecord, JobStore, ProjectConfig};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-artifacts-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn project_config(root: &Path, globs: &[&str], allow_empty: bool) -> ProjectConfig {
    ProjectConfig {
        root: root.to_string_lossy().into_owned(),
        preflight_script: "scripts/preflight.sh".to_owned(),
        build_script: "scripts/build.sh".to_owned(),
        package_mode: false,
        allowed_packages: Vec::new(),
        artifact_globs: globs.iter().map(|value| (*value).to_owned()).collect(),
        env_file: None,
        allow_empty_artifacts: allow_empty,
    }
}

/// Creates a project, a job, and the job-store root. Collection goes through
/// [`collect_artifacts_into`] with the explicit root: the process-wide global
/// is one-shot and only [`global_store_root_is_one_shot_and_refuses_retarget`]
/// may touch it.
fn setup(temp: &TempDir, globs: &[&str], allow_empty: bool) -> (ProjectConfig, JobRecord, PathBuf) {
    let project_root = temp.0.join("project");
    fs::create_dir_all(&project_root).unwrap();
    let store_root = temp.0.join("state");
    let store = JobStore::open(&store_root).unwrap();
    let job = store.create("req-art", "alpha", &[]).unwrap();
    (
        project_config(&project_root, globs, allow_empty),
        job,
        store_root,
    )
}

fn manifest_path(temp: &TempDir, job: &JobRecord) -> PathBuf {
    temp.0
        .join("state")
        .join("jobs")
        .join(&job.job_id)
        .join("artifacts")
        .join("manifest.json")
}

fn read_manifest(temp: &TempDir, job: &JobRecord) -> ArtifactManifest {
    let bytes = fs::read(manifest_path(temp, job)).unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

fn code_of(error: &ArtifactError) -> &'static str {
    error.code()
}

/// The process-wide root must fail closed: one-shot per process, idempotent
/// for the same canonical root, and a refused retarget must not move in-flight
/// or later collection to the second root.
#[test]
fn global_store_root_is_one_shot_and_refuses_retarget() {
    let temp = TempDir::new("global");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let canonical = fs::canonicalize(&store_root).unwrap();

    // First binding succeeds and the same canonical root is idempotent.
    set_store_root(&store_root).unwrap();
    set_store_root(&canonical).unwrap();

    // A different, existing root is refused with the closed refusal code.
    let other = temp.0.join("other-state");
    fs::create_dir_all(&other).unwrap();
    let error = set_store_root(&other).unwrap_err();
    assert_eq!(code_of(&error), "store_unconfigured");

    // The refused retarget must not move collection: the manifest lands under
    // the first root, and nothing at all is written under the second.
    let out = PathBuf::from(&project.root).join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("firmware.bin"), b"firmware-v1").unwrap();
    let manifest = collect_artifacts(&project, &job).unwrap();
    assert_eq!(manifest.entries.len(), 1);
    assert_eq!(manifest.entries[0].relative_path, "out/firmware.bin");
    assert!(manifest_path(&temp, &job).exists());
    assert!(!other.join("jobs").exists());
}

#[test]
fn configured_files_are_copied_into_job_owned_storage() {
    let temp = TempDir::new("copy");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let root = PathBuf::from(&project.root);
    let out = root.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("firmware.bin"), b"firmware-v1").unwrap();

    let manifest = collect_artifacts_into(&project, &job, &store_root).unwrap();
    assert_eq!(manifest.entries.len(), 1);
    let entry: &ArtifactEntry = &manifest.entries[0];
    assert_eq!(entry.relative_path, "out/firmware.bin");
    assert_eq!(entry.len, 11);

    let stored = temp
        .0
        .join("state")
        .join("jobs")
        .join(&job.job_id)
        .join("artifacts")
        .join(&entry.relative_path);
    assert_eq!(fs::read(&stored).unwrap(), b"firmware-v1");

    let on_disk = read_manifest(&temp, &job);
    assert_eq!(on_disk, manifest);
    assert_eq!(entry.sha256.len(), 64);
    assert!(entry.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
}

#[test]
fn source_mutation_after_collection_does_not_change_copy_or_hash() {
    let temp = TempDir::new("immutable");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let root = PathBuf::from(&project.root);
    let out = root.join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("a.bin"), b"original").unwrap();

    let first = collect_artifacts_into(&project, &job, &store_root).unwrap();
    let original_hash = first.entries[0].sha256.clone();
    let stored = temp
        .0
        .join("state")
        .join("jobs")
        .join(&job.job_id)
        .join("artifacts")
        .join(&first.entries[0].relative_path);

    fs::write(out.join("a.bin"), b"mutated-after-collection").unwrap();

    assert_eq!(fs::read(&stored).unwrap(), b"original");
    assert_eq!(first.entries[0].sha256, original_hash);
    let manifest = read_manifest(&temp, &job);
    assert_eq!(manifest.entries[0].sha256, original_hash);
}

#[test]
fn glob_escape_is_refused() {
    let temp = TempDir::new("escape");
    let (project, job, store_root) = setup(&temp, &["out/../secrets/*.bin"], false);
    let error = collect_artifacts_into(&project, &job, &store_root).unwrap_err();
    assert_eq!(code_of(&error), "path_escape");
    let message = error.to_string();
    assert!(!message.contains("secrets"));
    assert!(!message.contains(temp.0.to_string_lossy().as_ref()));

    // Absolute globs are refused even if a matching file exists outside root.
    let (project2, job2, store_root2) = setup(&temp, &["/etc/passwd"], false);
    let error2 = collect_artifacts_into(&project2, &job2, &store_root2).unwrap_err();
    assert_eq!(code_of(&error2), "path_escape");
}

#[cfg(unix)]
#[test]
fn symlink_escape_is_refused() {
    let temp = TempDir::new("symlink");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let root = PathBuf::from(&project.root);
    fs::create_dir_all(root.join("out")).unwrap();
    let outside = temp.0.join("outside.bin");
    fs::write(&outside, b"secret").unwrap();
    symlink(&outside, root.join("out").join("leak.bin")).unwrap();

    let error = collect_artifacts_into(&project, &job, &store_root).unwrap_err();
    assert_eq!(code_of(&error), "path_escape");
    let message = error.to_string();
    assert!(!message.contains("secret"));
    assert!(!message.contains("outside"));
}

#[test]
fn over_cap_listing_refuses() {
    let temp = TempDir::new("overcap");
    let (project, job, store_root) = setup(&temp, &["out/**/*.bin"], false);
    let out = PathBuf::from(&project.root).join("out");
    fs::create_dir_all(&out).unwrap();
    for index in 0..1001 {
        fs::write(out.join(format!("f{index:04}.bin")), b"x").unwrap();
    }
    let error = collect_artifacts_into(&project, &job, &store_root).unwrap_err();
    assert_eq!(code_of(&error), "too_many_artifacts");
    // No partial manifest may be written.
    assert!(!manifest_path(&temp, &job).exists());
}

/// The collector must refuse a total relative path over the same 512-byte
/// bound the reader/MCP enforce, before it writes any artifact or manifest.
#[test]
fn over_long_total_relative_path_is_refused_at_collection() {
    let temp = TempDir::new("deep-over");
    let (project, job, store_root) = setup(&temp, &["out/**/*.bin"], false);
    let mut deep = PathBuf::from(&project.root).join("out");
    for index in 0..30 {
        deep.push(format!("seg{index:02}{}", "x".repeat(16))); // 21 bytes each
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("deep.bin"), b"deep").unwrap();
    // 4 + (30*21 + 29) + 9 = 672 bytes total — legal per-component and depth.
    assert_eq!(
        deep.strip_prefix(PathBuf::from(&project.root))
            .unwrap()
            .to_str()
            .unwrap()
            .len()
            + 9,
        672
    );

    let error = collect_artifacts_into(&project, &job, &store_root).unwrap_err();
    assert_eq!(code_of(&error), "artifact_too_large");
    let message = error.to_string();
    assert!(!message.contains("seg"));
    assert!(!message.contains(temp.0.to_string_lossy().as_ref()));
    assert!(
        !artifacts_dir(&store_root, &job.job_id).exists(),
        "no partial artifacts may be copied"
    );
    assert!(!manifest_path(&temp, &job).exists());
}

#[test]
fn no_match_fails_unless_allow_empty_artifacts() {
    let temp = TempDir::new("empty");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let error = collect_artifacts_into(&project, &job, &store_root).unwrap_err();
    assert_eq!(code_of(&error), "no_artifacts");

    let temp2 = TempDir::new("empty-allowed");
    let (project2, job2, store_root2) = setup(&temp2, &["out/*.bin"], true);
    let manifest = collect_artifacts_into(&project2, &job2, &store_root2).unwrap();
    assert!(manifest.entries.is_empty());
    let on_disk = read_manifest(&temp2, &job2);
    assert_eq!(on_disk, manifest);
}

// ---------- forged-manifest read-back guards ----------

fn digest_of(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn valid_sha() -> String {
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned()
}

fn entry(relative_path: &str) -> ArtifactEntry {
    ArtifactEntry {
        relative_path: relative_path.to_owned(),
        len: 4,
        sha256: valid_sha(),
    }
}

fn write_json_manifest(temp: &TempDir, job: &JobRecord, manifest: &ArtifactManifest) {
    let path = manifest_path(temp, job);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, serde_json::to_vec(manifest).unwrap()).unwrap();
}

/// Every forgery maps to one closed, path-free refusal.
fn assert_invalid(error: ArtifactError) {
    assert_eq!(error.code(), "artifacts_invalid");
    assert_eq!(error.to_string(), "the artifact manifest is invalid");
}

/// A read-back refusal must carry the closed code and safe sentence, and must
/// never echo a host path or a file name into its message.
fn assert_invalid_without_paths(error: &ArtifactError, temp: &TempDir, names: &[&str]) {
    assert_invalid(error.clone());
    let message = error.to_string();
    for name in names {
        assert!(
            !message.contains(name),
            "refusal leaked file name {name:?}: {message}"
        );
    }
    assert!(
        !message.contains(temp.0.to_string_lossy().as_ref()),
        "refusal leaked a host path: {message}"
    );
}

fn expect_invalid_entries(label: &str, entries: Vec<ArtifactEntry>) {
    let temp = TempDir::new(label);
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    write_json_manifest(&temp, &job, &ArtifactManifest { entries });
    let error = api_read_manifest(&store_root, &job.job_id).unwrap_err();
    assert_invalid(error);
}

#[test]
fn read_manifest_accepts_a_well_formed_manifest() {
    let temp = TempDir::new("read-ok");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    let bytes = b"firmware-v1";
    let manifest = ArtifactManifest {
        entries: vec![ArtifactEntry {
            relative_path: "out/firmware.bin".to_owned(),
            len: bytes.len() as u64,
            sha256: digest_of(bytes),
        }],
    };
    let stored = artifacts_dir(&store_root, &job.job_id).join("out/firmware.bin");
    fs::create_dir_all(stored.parent().unwrap()).unwrap();
    fs::write(&stored, bytes).unwrap();
    write_json_manifest(&temp, &job, &manifest);
    assert_eq!(
        api_read_manifest(&store_root, &job.job_id).unwrap(),
        manifest
    );
}

/// A collected manifest is only valid if the copied bytes still match it.
/// Swapping two entries' stored bytes (manifest untouched) and replacing an
/// entry with a symlink outside the job directory must both fail closed, while
/// the untouched collection still reads back every item. No refusal may echo a
/// host path or a file name.
#[cfg(unix)]
#[test]
fn a_swapped_or_symlinked_artifact_entry_fails_read_back() {
    let temp = TempDir::new("readback-tamper");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let out = PathBuf::from(&project.root).join("out");
    fs::create_dir_all(&out).unwrap();
    // Equal lengths isolate the digest check (not just the length check).
    fs::write(out.join("a.bin"), b"alpha-payload").unwrap();
    fs::write(out.join("b.bin"), b"bravo-payload").unwrap();

    let collected = collect_artifacts_into(&project, &job, &store_root).unwrap();
    assert_eq!(collected.entries.len(), 2);
    // (c) control: the untouched collection still returns every item.
    assert_eq!(
        api_read_manifest(&store_root, &job.job_id).unwrap(),
        collected
    );

    let base = artifacts_dir(&store_root, &job.job_id);
    let first = base.join(&collected.entries[0].relative_path);
    let second = base.join(&collected.entries[1].relative_path);
    let first_bytes = fs::read(&first).unwrap();
    let second_bytes = fs::read(&second).unwrap();
    assert_eq!(first_bytes.len(), second_bytes.len());
    assert_ne!(first_bytes, second_bytes);

    // (a) swap the two stored copies, leaving the manifest untouched.
    fs::write(&first, &second_bytes).unwrap();
    fs::write(&second, &first_bytes).unwrap();
    let error = api_read_manifest(&store_root, &job.job_id).unwrap_err();
    assert_invalid_without_paths(&error, &temp, &["a.bin", "b.bin"]);

    // Restore the copies so case (b) starts from a fully valid collection.
    fs::write(&first, &first_bytes).unwrap();
    fs::write(&second, &second_bytes).unwrap();
    assert_eq!(
        api_read_manifest(&store_root, &job.job_id).unwrap(),
        collected
    );

    // (b) replace one entry with a symlink to a file outside the job directory.
    fs::remove_file(&second).unwrap();
    let outside = temp.0.join("outside-secret.bin");
    fs::write(&outside, b"outside-secret-payload").unwrap();
    symlink(&outside, &second).unwrap();
    let error = api_read_manifest(&store_root, &job.job_id).unwrap_err();
    assert_invalid_without_paths(&error, &temp, &["outside-secret.bin"]);
}

/// No-over-rejection guard: a real collection with nested entries must still
/// read back every item after digest verification is added.
#[test]
fn an_untouched_collection_reads_back_every_item() {
    let temp = TempDir::new("readback-ok");
    let (project, job, store_root) = setup(&temp, &["out/**/*.bin"], false);
    let out = PathBuf::from(&project.root).join("out");
    fs::create_dir_all(out.join("nested")).unwrap();
    fs::write(out.join("one.bin"), b"one").unwrap();
    fs::write(out.join("nested").join("two.bin"), b"two-more").unwrap();

    let collected = collect_artifacts_into(&project, &job, &store_root).unwrap();
    assert_eq!(collected.entries.len(), 2);
    let read_back = api_read_manifest(&store_root, &job.job_id).unwrap();
    assert_eq!(read_back, collected);
    for entry in &read_back.entries {
        let stored = artifacts_dir(&store_root, &job.job_id).join(&entry.relative_path);
        assert_eq!(fs::read(&stored).unwrap().len() as u64, entry.len);
    }
}

#[test]
fn read_manifest_refuses_absolute_entry_path() {
    expect_invalid_entries("read-abs", vec![entry("/etc/passwd")]);
}

#[test]
fn read_manifest_refuses_parent_traversal_entry_path() {
    expect_invalid_entries("read-traversal", vec![entry("../../etc/passwd")]);
}

#[test]
fn read_manifest_refuses_dot_component_entry_path() {
    expect_invalid_entries("read-dot", vec![entry("out/./firmware.bin")]);
}

#[test]
fn read_manifest_refuses_backslash_entry_path() {
    expect_invalid_entries("read-backslash", vec![entry("out\\..\\firmware.bin")]);
}

#[test]
fn read_manifest_refuses_empty_entry_path() {
    expect_invalid_entries("read-empty", vec![entry("")]);
}

#[test]
fn read_manifest_refuses_overlong_entry_path() {
    expect_invalid_entries("read-longpath", vec![entry(&"a".repeat(513))]);
}

#[test]
fn read_manifest_refuses_non_hex_sha256() {
    let mut bad = entry("out/firmware.bin");
    bad.sha256 = "not-a-sha".to_owned();
    expect_invalid_entries("read-badsha", vec![bad]);
}

#[test]
fn read_manifest_refuses_uppercase_sha256() {
    let mut bad = entry("out/firmware.bin");
    bad.sha256 = bad.sha256.to_ascii_uppercase();
    expect_invalid_entries("read-uppersha", vec![bad]);
}

#[test]
fn read_manifest_refuses_oversized_declared_len() {
    let mut bad = entry("out/firmware.bin");
    bad.len = 512 * 1024 * 1024 + 1;
    expect_invalid_entries("read-len", vec![bad]);
}

#[test]
fn read_manifest_refuses_more_than_one_thousand_entries() {
    let entries = (0..1001)
        .map(|index| entry(&format!("out/f{index:04}.bin")))
        .collect();
    expect_invalid_entries("read-cap", entries);
}

#[test]
fn read_manifest_refuses_duplicate_entry_paths() {
    expect_invalid_entries(
        "read-dup",
        vec![entry("out/firmware.bin"), entry("out/firmware.bin")],
    );
}

#[test]
fn read_manifest_refuses_manifest_directory() {
    let temp = TempDir::new("read-dir");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    fs::create_dir_all(manifest_path(&temp, &job)).unwrap();
    let error = api_read_manifest(&store_root, &job.job_id).unwrap_err();
    assert_invalid(error);
}

#[cfg(unix)]
#[test]
fn read_manifest_refuses_symlinked_manifest() {
    let temp = TempDir::new("read-link");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    let outside = temp.0.join("forged-manifest.json");
    let manifest = ArtifactManifest {
        entries: vec![entry("/etc/passwd")],
    };
    fs::write(&outside, serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::create_dir_all(manifest_path(&temp, &job).parent().unwrap()).unwrap();
    symlink(&outside, manifest_path(&temp, &job)).unwrap();
    let error = api_read_manifest(&store_root, &job.job_id).unwrap_err();
    assert_invalid(error);
}

// ---------- real-binary read-back guards ----------

#[cfg(unix)]
fn run_artifacts_cli(store_root: &Path, job_id: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kiln"))
        .env("KILN_STATE", store_root)
        .args(["--json", "artifacts", "list", "--job", job_id])
        .output()
        .unwrap()
}

#[cfg(unix)]
fn assert_cli_rejected(store_root: &Path, job_id: &str, label: &str) {
    let output = run_artifacts_cli(store_root, job_id);
    assert!(!output.status.success(), "{label}: CLI must exit non-zero");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|error| panic!("{label}: malformed envelope ({error}): {stdout}"));
    assert_eq!(value["ok"], false, "{label}: {stdout}");
    assert_eq!(value["kind"], "error", "{label}: {stdout}");
    assert_eq!(value["code"], "artifacts_invalid", "{label}: {stdout}");
    assert!(value.get("data").is_none(), "{label}: {stdout}");
    assert!(!stdout.contains("passwd"), "{label}: {stdout}");
    assert!(!stdout.contains("relative_path"), "{label}: {stdout}");
}

#[cfg(unix)]
#[test]
fn cli_rejects_forged_absolute_path() {
    let temp = TempDir::new("cli-abs");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    write_json_manifest(
        &temp,
        &job,
        &ArtifactManifest {
            entries: vec![entry("/etc/passwd")],
        },
    );
    assert_cli_rejected(&store_root, &job.job_id, "absolute path");
}

#[cfg(unix)]
#[test]
fn cli_rejects_forged_traversal_path() {
    let temp = TempDir::new("cli-traversal");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    write_json_manifest(
        &temp,
        &job,
        &ArtifactManifest {
            entries: vec![entry("../../etc/passwd")],
        },
    );
    assert_cli_rejected(&store_root, &job.job_id, "traversal path");
}

#[cfg(unix)]
#[test]
fn cli_rejects_forged_sha256() {
    let temp = TempDir::new("cli-sha");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    let mut bad = entry("out/firmware.bin");
    bad.sha256 = "not-a-sha".to_owned();
    write_json_manifest(&temp, &job, &ArtifactManifest { entries: vec![bad] });
    assert_cli_rejected(&store_root, &job.job_id, "bad sha256");
}

#[cfg(unix)]
#[test]
fn cli_rejects_manifest_with_1001_entries() {
    let temp = TempDir::new("cli-cap");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    let entries = (0..1001)
        .map(|index| entry(&format!("out/f{index:04}.bin")))
        .collect();
    write_json_manifest(&temp, &job, &ArtifactManifest { entries });
    assert_cli_rejected(&store_root, &job.job_id, "1001 entries");
}

#[cfg(unix)]
#[test]
fn cli_rejects_symlinked_manifest() {
    let temp = TempDir::new("cli-link");
    let (_project, job, store_root) = setup(&temp, &["out/*.bin"], true);
    let outside = temp.0.join("forged-manifest.json");
    fs::write(
        &outside,
        serde_json::to_vec(&ArtifactManifest {
            entries: vec![entry("/etc/passwd")],
        })
        .unwrap(),
    )
    .unwrap();
    fs::create_dir_all(manifest_path(&temp, &job).parent().unwrap()).unwrap();
    symlink(&outside, manifest_path(&temp, &job)).unwrap();
    assert_cli_rejected(&store_root, &job.job_id, "symlinked manifest");
}

#[cfg(unix)]
#[test]
fn cli_lists_a_real_collected_manifest() {
    let temp = TempDir::new("cli-real");
    let (project, job, store_root) = setup(&temp, &["out/*.bin"], false);
    let out = PathBuf::from(&project.root).join("out");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("firmware.bin"), b"firmware-v1").unwrap();
    let collected = collect_artifacts_into(&project, &job, &store_root).unwrap();

    let output = run_artifacts_cli(&store_root, &job.job_id);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["kind"], "artifacts");
    assert_eq!(value["data"]["job_id"], job.job_id);
    assert_eq!(value["data"]["total"], 1);
    assert_eq!(
        value["data"]["items"][0]["relative_path"],
        "out/firmware.bin"
    );
    assert_eq!(
        value["data"]["items"][0]["sha256"],
        collected.entries[0].sha256
    );
}
