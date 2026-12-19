//! Where the device listens, resolved once at boot.
//!
//! The helper used to name `127.0.0.1:18090` in three constants. That was right while the port
//! was a constant of the product; it is a deployment choice now (`--port` on the launcher's service
//! command line, canonical `7737` since 2026-11-04), and a helper that dials a hardcoded port
//! reports "not running" for a device that is serving.
//!
//! The device writes the port it actually bound to `<data>/device.port`, beside `state.json`, and a
//! per-boot copy to the narrow user-readable public pointer `C:\ProgramData\SummriseHelper\device.port`.
//! The helper runs as the logged-in user while `<install>\data` is SYSTEM/Administrators only, so the
//! public pointer is the normal source; `<install>\data` (derived from this executable's install
//! directory) and the legacy `C:\ProgramData\Summrise` are fallbacks. `SUMMRISE_DATA` remains an
//! explicit override for tests and non-default installs, and `SUMMRISE_PORT` still wins outright.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::layout;

/// The port a device serves on when nothing else names one. The same number `summrise-device` and
/// `summrise-launch` default to.
pub const DEFAULT_PORT: u16 = 7_737;

/// The device's loopback port: the environment, its own port file, then [`DEFAULT_PORT`].
pub fn device_port() -> u16 {
    static PORT: OnceLock<u16> = OnceLock::new();
    *PORT.get_or_init(|| env_port().or_else(port_from_files).unwrap_or(DEFAULT_PORT))
}

fn env_port() -> Option<u16> {
    std::env::var_os("SUMMRISE_PORT")
        .and_then(|value| {
            value
                .to_str()
                .and_then(|text| text.trim().parse::<u16>().ok())
        })
        .filter(|port| *port != 0)
}

fn port_from_files() -> Option<u16> {
    let explicit = std::env::var_os("SUMMRISE_DATA").map(PathBuf::from);
    let install = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let candidates = layout::port_file_candidates(
        explicit.as_deref(),
        Path::new(layout::PUBLIC_POINTER_DIR),
        install.as_deref(),
        Path::new(layout::LEGACY_DATA_DIR),
    );
    layout::first_port(&candidates)
}

/// `http://127.0.0.1:<port>/` — the device-local React page at the root (panel-retirement S3
/// root flip; S2 pointed at `/console-app`, which remains as an alias until S5). The device
/// serves it by default on loopback. The one-release kill-switch
/// `SUMMRISE_DEVICE_CONSOLE_PAGE=0` used to restore the panel document at `/`; that page retired
/// (panel-retirement S4), so the flag now only turns the local page off until S5 removes it.
pub fn local_react_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| format!("http://127.0.0.1:{}/", device_port()))
}

/// `127.0.0.1:<port>` — where the health document and the helper registration go.
pub fn health_addr() -> &'static str {
    static ADDR: OnceLock<String> = OnceLock::new();
    ADDR.get_or_init(|| format!("127.0.0.1:{}", device_port()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_is_the_canonical_port() {
        assert_eq!(DEFAULT_PORT, 7_737);
    }

    #[test]
    fn the_two_addresses_agree_on_the_port() {
        let port = device_port();
        assert!(
            local_react_url().ends_with(&format!(":{port}/")),
            "{}",
            local_react_url()
        );
        assert_eq!(health_addr(), format!("127.0.0.1:{port}"));
    }
}

#[cfg(test)]
mod port_file_tests {
    use super::*;

    #[test]
    fn a_port_file_is_read_trimmed_and_zero_is_no_port() {
        let dir = std::env::temp_dir().join(format!("summrise-port-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("device.port");
        std::fs::write(&path, " 18090\n").unwrap();
        assert_eq!(layout::first_port(&[path.clone()]), Some(18090));
        std::fs::write(&path, "0").unwrap();
        assert_eq!(layout::first_port(&[path.clone()]), None);
        std::fs::write(&path, "not a port").unwrap();
        assert_eq!(layout::first_port(&[path.clone()]), None);
        assert_eq!(layout::first_port(&[dir.join("missing")]), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
