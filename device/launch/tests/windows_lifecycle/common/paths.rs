//! The paths the test drives: the installed binaries and the system tools.

use super::*;

pub(crate) fn launcher_exe() -> &'static str {
    env!("CARGO_BIN_EXE_summrise-launch")
}

/// `%SystemRoot%\System32\<name>`, so a test never depends on PATH ordering.
pub(crate) fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    PathBuf::from(root).join("System32").join(name)
}

/// The `summrise-device.exe` that `cargo build --workspace` produced.
///
/// An integration test's own executable lives in `target\<profile>\deps\`, while binaries live one
/// directory up in `target\<profile>\`. Both are checked — `current_exe()`'s directory first, as the
/// brief says, then its parent — and `CARGO_BIN_EXE_summrise-launch`'s directory covers a custom
/// `CARGO_TARGET_DIR`. A missing binary is a build-order error and says so, because a test that
/// silently skips the product is the green this repository refuses.
pub(crate) fn device_exe() -> PathBuf {
    let test_exe = std::env::current_exe().expect("resolve this test's own path");
    let test_dir = test_exe.parent().expect("the test binary has a directory");
    let mut candidates = vec![
        test_dir.join("summrise-device.exe"),
        test_dir.join("..").join("summrise-device.exe"),
    ];
    if let Some(bin_dir) = Path::new(launcher_exe()).parent() {
        candidates.push(bin_dir.join("summrise-device.exe"));
    }
    if let Some(found) = candidates.iter().find(|candidate| candidate.is_file()) {
        return found.clone();
    }
    let looked = candidates
        .iter()
        .map(|candidate| format!("  {}", candidate.display()))
        .collect::<Vec<_>>()
        .join("\n");
    panic!(
        "cannot find summrise-device.exe. Looked in:\n{looked}\n\
         The lifecycle test drives the built binary, not a test harness, so run\n\
         \n    cargo build --manifest-path device/Cargo.toml --workspace\n\
         \nbefore `cargo test`. The CI Windows job does that first."
    )
}
