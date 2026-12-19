//! Where the helper looks for the device on Windows, and the data-root layout behind those paths.
//!
//! The helper runs in the logged-in user's session while the device runs as SYSTEM. The device's
//! data root is now `<install>\data` and its DACL is SYSTEM and Administrators only, so the helper
//! must not depend on reading it as the user. What crosses the user boundary is the narrow
//! per-boot public pointer directory `C:\ProgramData\SummriseHelper` (ProgramData's inherited ACL
//! lets users read, not write):
//!
//! - `helper.token` — this boot's helper registration token, written by the device and read by the
//!   helper; per boot, not a durable product credential.
//! - `device.port` — the loopback port the device bound, written beside the token so the tray and
//!   helper can find the live process without reading the protected data root.
//!
//! The helper still falls back to `<install>\data\device.port` (from its own executable directory,
//! which is the install root) and then the legacy `C:\ProgramData\Summrise\device.port` for old
//! installs that have not been migrated. `SUMMRISE_DATA` / `SUMMRISE_HELPER_DATA` remain explicit
//! overrides for tests and non-default installs.
//!
//! This module is plain `std` and compiled on every platform so the path-order decision has Linux
//! tests; the Win32 helper modules only feed it the real base directories.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use std::path::{Path, PathBuf};

/// The data directory name under `<install>`.
pub const DATA_DIR_NAME: &str = "data";

/// The port file name inside a data directory (and in the public pointer directory).
pub const PORT_FILE: &str = "device.port";

/// The public pointer directory: per-boot token/port only, user-readable, not product data.
pub const PUBLIC_POINTER_DIR: &str = r"C:\ProgramData\SummriseHelper";

/// The helper's public token file name inside [`PUBLIC_POINTER_DIR`].
pub const PUBLIC_TOKEN_FILE: &str = "helper.token";

/// The legacy machine-wide data root written by installers through 2.2.1.
pub const LEGACY_DATA_DIR: &str = r"C:\ProgramData\Summrise";

/// `<install>\data` from an install root.
pub fn install_data_dir(install: &Path) -> PathBuf {
    install.join(DATA_DIR_NAME)
}

/// The public helper token path under `public_pointer_dir`.
pub fn public_token_path(public_pointer_dir: &Path) -> PathBuf {
    public_pointer_dir.join(PUBLIC_TOKEN_FILE)
}

/// The port files to try, in precedence order.
///
/// * `explicit_data` (`SUMMRISE_DATA`): the explicit data root first, then the public pointer.
///   This keeps a test or non-default install authoritative over any stale public pointer.
/// * otherwise: the user-readable public pointer first (the normal path, because the protected
///   `<install>\data` cannot be read by the logged-in user), then `<install>\data\device.port`,
///   then the legacy ProgramData copy while an old install awaits migration.
pub fn port_file_candidates(
    explicit_data: Option<&Path>,
    public_pointer_dir: &Path,
    install_dir: Option<&Path>,
    legacy_data_dir: &Path,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(data) = explicit_data {
        candidates.push(data.join(PORT_FILE));
        candidates.push(public_pointer_dir.join(PORT_FILE));
        return candidates;
    }
    candidates.push(public_pointer_dir.join(PORT_FILE));
    if let Some(install) = install_dir {
        candidates.push(install_data_dir(install).join(PORT_FILE));
    }
    let legacy = legacy_data_dir.join(PORT_FILE);
    if !candidates.contains(&legacy) {
        candidates.push(legacy);
    }
    candidates
}

/// Read the first valid port from `candidates`, in order.
///
/// The parsing rule matches the helper's other port reader: trimmed text, a `u16`, and zero treated
/// as "no port".
pub fn first_port(candidates: &[PathBuf]) -> Option<u16> {
    candidates.iter().find_map(|path| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| text.trim().parse::<u16>().ok())
            .filter(|port| *port != 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> TestDir {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-helper-layout-{}-{}-{tag}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create test root");
            TestDir(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, text).expect("write");
    }

    #[test]
    fn the_install_data_root_is_under_the_install_directory() {
        let install = Path::new(r"C:\Program Files\Summrise");
        assert_eq!(install_data_dir(install), install.join(DATA_DIR_NAME));
        assert!(install_data_dir(install).ends_with("data"));
        assert_eq!(DATA_DIR_NAME, "data");
        assert_eq!(PUBLIC_POINTER_DIR, r"C:\ProgramData\SummriseHelper");
        assert_eq!(LEGACY_DATA_DIR, r"C:\ProgramData\Summrise");
    }

    #[test]
    fn the_public_pointer_is_tried_before_the_protected_data_root_and_legacy() {
        let public = Path::new(r"C:\ProgramData\SummriseHelper");
        let install = Path::new(r"C:\Program Files\Summrise");
        let legacy = Path::new(r"C:\ProgramData\Summrise");
        let candidates = port_file_candidates(None, public, Some(install), legacy);
        assert_eq!(
            candidates,
            vec![
                public.join("device.port"),
                install.join("data").join("device.port"),
                legacy.join("device.port"),
            ],
            "user-readable public pointer, then <install>\\data, then the legacy root"
        );
    }

    #[test]
    fn an_explicit_data_root_wins_over_a_stale_public_pointer() {
        let public = Path::new(r"C:\ProgramData\SummriseHelper");
        let explicit = Path::new(r"D:\custom-summrise-data");
        let candidates = port_file_candidates(
            Some(explicit),
            public,
            Some(Path::new(r"C:\Program Files\Summrise")),
            Path::new(r"C:\ProgramData\Summrise"),
        );
        assert_eq!(
            candidates,
            vec![explicit.join("device.port"), public.join("device.port")],
            "SUMMRISE_DATA stays authoritative; the public pointer is only its fallback"
        );
    }

    #[test]
    fn without_an_install_directory_the_public_pointer_then_legacy_remain() {
        let public = Path::new(r"C:\ProgramData\SummriseHelper");
        let legacy = Path::new(r"C:\ProgramData\Summrise");
        assert_eq!(
            port_file_candidates(None, public, None, legacy),
            vec![public.join("device.port"), legacy.join("device.port")]
        );
    }

    #[test]
    fn selection_reads_the_user_readable_pointer_and_falls_through_legacy() {
        let dir = TestDir::new("selection");
        let public = dir.path().join("SummriseHelper");
        let install = dir.path().join("install");
        let legacy = dir.path().join("legacy");
        let candidates = port_file_candidates(None, &public, Some(&install), &legacy);

        write(&install.join("data").join("device.port"), "7737\n");
        write(&legacy.join("device.port"), "18090\n");
        assert_eq!(
            first_port(&candidates),
            Some(7737),
            "the <install>\\data copy is used when the public pointer is absent"
        );
        write(&public.join("device.port"), "18091\n");
        assert_eq!(
            first_port(&candidates),
            Some(18091),
            "when the device publishes the pointer the public user-readable copy wins"
        );
        std::fs::remove_file(public.join("device.port")).expect("remove public pointer");
        std::fs::remove_file(install.join("data").join("device.port"))
            .expect("remove install port");
        assert_eq!(
            first_port(&candidates),
            Some(18090),
            "an unmigrated install's legacy copy remains discoverable"
        );
    }

    #[test]
    fn an_explicit_data_root_reads_before_the_public_pointer() {
        let dir = TestDir::new("explicit");
        let public = dir.path().join("SummriseHelper");
        let explicit = dir.path().join("explicit");
        write(&explicit.join("device.port"), "17737\n");
        write(&public.join("device.port"), "18091\n");
        let candidates = port_file_candidates(
            Some(&explicit),
            &public,
            Some(&dir.path().join("install")),
            &dir.path().join("legacy"),
        );
        assert_eq!(first_port(&candidates), Some(17737));
    }

    #[test]
    fn the_public_token_path_is_the_narrow_pointer_file() {
        assert_eq!(
            public_token_path(Path::new(PUBLIC_POINTER_DIR)),
            Path::new(PUBLIC_POINTER_DIR).join(PUBLIC_TOKEN_FILE)
        );
    }
}
