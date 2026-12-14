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
/// The flag naming the team's pinned certificate set, which turns on Access trust.
pub const ACCESS_JWKS_FLAG: &str = "--access-jwks";
/// The flag naming the Access application's audience tag.
pub const ACCESS_AUD_FLAG: &str = "--access-aud";
/// The flag naming the Access team's issuer.
pub const ACCESS_ISSUER_FLAG: &str = "--access-issuer";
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

/// The flag naming the reverse proxy whose `X-Forwarded-User` this console believes.
///
/// Optional, and off by default. When set, a request whose peer address is exactly this proxy is the
/// operator the header names — the fact that lets a tailnet-only deployment open straight into the
/// page instead of asking for a 64-character secret. Every other peer is still asked for the token:
/// the header is a claim, and only the configured address may make it.
pub const TRUSTED_PROXY_FLAG: &str = "--trusted-proxy";

/// Whether an authenticated operator may take the unredacted `/ops` view. On by default; the
/// redacted read is always available.
pub const OPS_VIEW_FLAG: &str = "--ops-view";

/// Whether an authenticated operator may take over a device from `/ops`. Off by default.
pub const OPS_TAKEOVER_FLAG: &str = "--ops-takeover";
/// The flag naming the one upstream the frame relay may dial.
///
/// Optional. Without it the console relays no frames: the `/ops/frames` WebSocket upgrade fails
/// closed instead of dialing something a request named. The value is a `ws://` or `wss://` URL and is
/// the allowlist: nothing a client sends can replace it.
pub const OPS_FRAME_UPSTREAM_FLAG: &str = "--ops-frame-upstream";

/// The flag naming the private file holding the device capability token for that upstream.
///
/// Required with [`OPS_FRAME_UPSTREAM_FLAG`] and meaningless without it. A file rather than a value
/// because it is a credential: command lines are visible to every process on the host.
pub const OPS_DEVICE_TOKEN_FLAG: &str = "--ops-device-token-file";

/// The flag naming the device a per-attempt frame grant is signed for.
///
/// The preferred credential: the console signs a short-lived, frames-only grant with the grant key
/// the device already pins, instead of presenting this boot's broad panel token. Required with
/// [`OPS_FRAME_UPSTREAM_FLAG`] unless the legacy [`OPS_DEVICE_TOKEN_FLAG`] is given, and mutually
/// exclusive with it. The value is the device id: 64 lowercase hex characters.
pub const OPS_FRAME_DEVICE_FLAG: &str = "--ops-frame-device";

/// The port the console serves on when `--port` is not given.
pub const DEFAULT_PORT: u16 = 18_082;

/// The address the console binds when `--bind` is not given: loopback, so an operator has to ask
/// for the network explicitly. The TLS-terminator deployment passes `--bind 0.0.0.0`.
pub const DEFAULT_BIND: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
