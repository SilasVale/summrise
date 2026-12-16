//! Real-binary acceptance for the console command line: the login-link one-shot is gone.
//!
//! `--login-link` used to be handled before `Config::from_args`, so the flag never reached the
//! config parser and the process minted a code file. Now it is just an unknown argument: exit 1,
//! no code file, and no pre-dispatch left to resurrect it.

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_summrise-console");

static NEXT: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-console-cli-{}-{}-{n}",
            label,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn login_link_is_no_longer_a_console_mode() {
    let dir = TempDir::new("login-link");
    let output = Command::new(BIN)
        .args(["--login-link", "https://console.example", "--data"])
        .arg(&dir.0)
        .output()
        .expect("the console binary runs");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "the unknown flag is exit 1: {stderr}"
    );
    assert!(
        stderr.contains("unknown argument '--login-link'"),
        "the flag falls through to the config parser: {stderr}"
    );
    assert!(
        !dir.0.join("login.code").exists(),
        "the retired one-shot wrote <data>/login.code; nothing may be written now"
    );
}
