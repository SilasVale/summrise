//! The command-line flag names this console reads, and their defaults.

use std::net::{IpAddr, Ipv4Addr};

/// The flag holding the operator's 32-byte token.
pub const OPERATOR_TOKEN_FLAG: &str = "--operator-token-file";
/// The flag holding the grant key's 32-byte Ed25519 seed.
pub const GRANT_KEY_FLAG: &str = "--grant-key-file";
/// The flag holding the epoch subkey's 32-byte Ed25519 seed.
pub const SUBKEY_KEY_FLAG: &str = "--subkey-key-file";
/// The flag holding the root-signed epoch subkey certificate (JSON).
pub const SUBKEY_CERTIFICATE_FLAG: &str = "--subkey-certificate-file";
/// The flag naming the lowest epoch subkey this console still mints from (revocation floor).
pub const SUBKEY_MIN_EPOCH_FLAG: &str = "--subkey-min-epoch";
/// The flag naming the directory whose `devices.json` is the registry.
pub const DATA_FLAG: &str = "--data";
/// The flag naming the address to listen on.
pub const BIND_FLAG: &str = "--bind";
/// The flag naming the label this console reports on `/health`.
pub const VERSION_FLAG: &str = "--version";

/// The version this console was BUILT as.
///
/// `--version` used to be the only source, and it was written by hand into a launcher script — which
/// drifted: the page said 0.3.17 for a day after 0.3.18 shipped. The build knows the answer, so the
/// release passes it in and the flag stays only as an override for a hand-run build.
pub fn default_version() -> String {
    include_str!(concat!(env!("OUT_DIR"), "/version.txt"))
        .trim()
        .to_owned()
}
/// The flag naming the listening port.
pub const PORT_FLAG: &str = "--port";

/// Whether the console serves entry-door frames on its device channels (C3-3). Off by default:
/// a console that was never told an entry exists refuses those frames like any unknown frame.
pub const ENTRY_LISTENER_FLAG: &str = "--entry-listener";

/// The flag naming the mesh broker this console asks about a device.
///
/// Optional: without it the console has no mesh view and every readiness question answers "not
/// configured". The broker is contacted for a readiness answer, never for operator traffic.
pub const MESH_BROKER_FLAG: &str = "--mesh-broker";

/// The flag naming the broker's pinned Ed25519 public key (64 hex characters).
pub const MESH_BROKER_PIN_FLAG: &str = "--mesh-broker-pin";

/// The flag naming the broker's next pin, trusted during a rotation.
pub const MESH_BROKER_PIN_NEXT_FLAG: &str = "--mesh-broker-pin-next";

/// The flag explicitly allowing plaintext HTTP to a non-local broker.
pub const MESH_BROKER_ALLOW_INSECURE_FLAG: &str = "--mesh-broker-allow-insecure";

/// The port the console serves on when `--port` is not given.
pub const DEFAULT_PORT: u16 = 18_082;

/// The address the console binds when `--bind` is not given: loopback, so an operator has to ask
/// for the network explicitly. The TLS-terminator deployment passes `--bind 0.0.0.0`.
pub const DEFAULT_BIND: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
