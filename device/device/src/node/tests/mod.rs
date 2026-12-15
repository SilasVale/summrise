//! The node tests, one file per cluster.

use std::fs;

use super::*;
use crate::test_support::TempDir;

mod epoch;
mod id;
mod panel;
mod pin_file;
mod registration;
mod workspace_pin;

/// A data directory that exists, the way the app's own does before the identity is loaded.
fn data_dir(label: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    (dir, data)
}

/// A configuration for the node tests: only `data` and `port` mean anything to the view.
fn config(dir: &TempDir, data: std::path::PathBuf, port: u16) -> Config {
    Config {
        install: dir.join("install"),
        data,
        port,
        token_file: dir.join("token"),
        files_root: dir.join("workspace"),
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    }
}

/// One node id as the tests spell it: 64 lowercase hex characters.
fn node_id() -> NodeId {
    NodeId::parse(&"0123456789abcdef".repeat(4)).expect("64 lowercase hex is a node id")
}

/// Whether `text` contains a run of exactly 64 hex digits - the shape of a node id.
fn contains_64_hex_run(text: &str) -> bool {
    text.split(|ch: char| !ch.is_ascii_hexdigit())
        .any(|run| run.len() == 64)
}
