//! A real console for the remaining route unit tests.
//!
//! Every test below drives a real router over a throwaway data directory, with the same config a
//! deployment passes. It replaces the old shared helper that the removed `/ops` test module carried.

use super::*;

/// A real console loaded from a throwaway data dir — no network, no edge, no env flag.
pub(crate) fn real_console() -> Console {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("summrise-console-test-{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let key = dir.join("grant.key");
    std::fs::write(&key, "22".repeat(32)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = Config {
        grant_key_file: key,
        subkey: None,
        data: dir,
        bind: "127.0.0.1".parse().unwrap(),
        port: 0,
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        version: "test".to_owned(),
        entry_listener: false,
    };
    Console::load_with_clock(&config, || 1_000).unwrap()
}
