//! The release scripts' signing-key directory: one override, `SUMMRISE_KEYS_DIR`.
//!
//! Breaks caught: `release-canary.sh` ignored the override and signed with a stale hard-coded
//! path, so a key rotation or a second key set silently signed with the old seeds.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise release paths {} {}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_executable(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run the real `release-canary.sh` from a scratch copy whose one collaborator is a stub, and
/// return the argument vector the publish stub received plus the HOME the script saw.
fn recorded_publish_args(keys: Option<&Path>) -> (Vec<String>, PathBuf) {
    let dir = TempDir::new();
    fs::create_dir_all(dir.join("scripts")).unwrap();
    fs::copy(
        repo().join("scripts/release-canary.sh"),
        dir.join("scripts/release-canary.sh"),
    )
    .unwrap();
    // The script under test is the real one; only its collaborator is a fixture, and it records
    // what it was handed, so the assertion is about the script's own argument construction.
    write_executable(
        &dir.join("scripts/publish-canary.bash"),
        "#!/usr/bin/env bash\nset -euo pipefail\nprintf '%s\\n' \"$@\" > \"$FIXTURE_ARGS\"\n",
    );
    let home = dir.join("home");
    let mut command = Command::new("/bin/bash");
    command
        .arg(dir.join("scripts/release-canary.sh"))
        .arg("2.0.987")
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &home)
        .env("FIXTURE_ARGS", dir.join("args"))
        .env("SUMMRISE_MIRROR", "http://127.0.0.1:1")
        .env("SUMMRISE_MIRROR_DIR", dir.join("mirror"));
    if let Some(keys) = keys {
        command.env("SUMMRISE_KEYS_DIR", keys);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "release-canary.sh failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let recorded = fs::read_to_string(dir.join("args")).unwrap();
    assert!(
        !recorded.contains("summrise/canary-kit"),
        "the stale hard-coded key path is gone:\n{recorded}"
    );
    (recorded.lines().map(str::to_owned).collect(), home)
}

fn value_of<'a>(args: &'a [String], flag: &str) -> &'a str {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].as_str())
        .unwrap_or_else(|| panic!("{flag} is passed: {args:?}"))
}

fn assert_keys(args: &[String], keys: &Path) {
    for (flag, seed) in [
        ("--launcher-key", "launcher.seed"),
        ("--release-key", "release.seed"),
    ] {
        assert_eq!(
            Path::new(value_of(args, flag)),
            keys.join(seed),
            "{flag} points into the signing-key directory: {args:?}"
        );
    }
}

#[test]
fn release_canary_takes_the_signing_keys_from_summrise_keys_dir() {
    let dir = TempDir::new();
    let keys = dir.join("keys elsewhere");
    fs::create_dir_all(&keys).unwrap();
    let (args, _home) = recorded_publish_args(Some(&keys));
    assert_keys(&args, &keys);
}

#[test]
fn release_canary_defaults_to_the_documented_archive() {
    let (args, home) = recorded_publish_args(None);
    assert_keys(&args, &home.join("canary-kit-archive-2026-10-22/keys"));
}
