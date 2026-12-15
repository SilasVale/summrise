//! The flags, file names and ports the configuration is read from.
//!
//! One spelling for each fact: the parser, the persisted files and the refusal messages all name
//! it here, so a flag is accepted, written and refused under the same string. These values are the
//! operator's interface, so changing one is a compatibility decision rather than a refactor.

/// Port the app serves on when neither `--port` nor `SUMMRISE_PORT` is set. `7737` since 2026-11-04
/// (the operator's fleet convention; `18080` before it).
pub const DEFAULT_PORT: u16 = 7_737;

/// The flag naming the console's base URL. Absent means the console link is off.
pub const CONSOLE_URL_FLAG: &str = "--console-url";

/// The flag naming the file the console's registration response was saved to.
pub const CONSOLE_TOKEN_FLAG: &str = "--console-token-file";

/// The flag naming the mesh rendezvous broker's origin. Absent means the mesh link is off.
pub const MESH_BROKER_FLAG: &str = "--mesh-broker";

/// The flag naming the mesh relay floor's address.
///
/// A relay without a broker is a configuration error rather than a silently ignored fact: the
/// relay is only reachable by a peer the rendezvous introduced, so the pair is useless alone.
pub const MESH_RELAY_FLAG: &str = "--mesh-relay";

/// The flag naming the mesh STUN reflector's address.
///
/// A STUN reflector without a broker is the same kind of half-fact as a relay without one: the
/// reflection only names the address this device publishes in the rendezvous, so there is nowhere
/// to publish it.
pub const MESH_STUN_FLAG: &str = "--mesh-stun";

/// The flag naming the mesh rendezvous brokers, comma-separated.
///
/// The legacy [`MESH_BROKER_FLAG`] is the one-element form: a config that names
/// both must agree, because an old binary would read only the legacy one.
pub const MESH_BROKERS_FLAG: &str = "--mesh-brokers";

/// The flag naming the mesh relay floors, comma-separated.
pub const MESH_RELAYS_FLAG: &str = "--mesh-relays";

/// The flag naming the broker's pinned Ed25519 public key (64 hex characters).
///
/// A pin is what makes an `https://` broker trustworthy without a CA: the client accepts the
/// certificate carrying exactly this key and nothing else. Without one the broker must stay on the
/// plaintext local/tailnet boundary.
pub const MESH_BROKER_PIN_FLAG: &str = "--mesh-broker-pin";

/// The flag naming the broker's NEXT pin, trusted during a rotation.
///
/// It is trusted *in addition* to the current pin, never instead of it: a rotation window where
/// only the new key is accepted would refuse the broker that has not switched yet.
pub const MESH_BROKER_PIN_NEXT_FLAG: &str = "--mesh-broker-pin-next";

/// The flag explicitly allowing plaintext HTTP to a non-local broker.
///
/// Off by default: plaintext to a public address leaks the lookup metadata and invites a man in
/// the middle. It exists for a broker behind an external TLS terminator, where the last hop is
/// trusted and plaintext.
pub const MESH_BROKER_ALLOW_INSECURE_FLAG: &str = "--mesh-broker-allow-insecure";

/// The flag naming the hub entry's loopback bind address (for example `127.0.0.1:7738`).
///
/// Only a hub binds it; a node has no hub-entry listener at all. A non-loopback value is refused:
/// the entry is loopback HTTP behind the deployment's TLS reverse proxy and never terminates TLS
/// itself.
pub const ENTRY_BIND_FLAG: &str = "--entry-bind";

/// The flag naming one allowed `Host` value for the hub entry; it may repeat.
pub const ENTRY_HOST_FLAG: &str = "--entry-host";

/// The flag naming the one proxy address whose forwarded headers the hub entry believes.
pub const ENTRY_TRUSTED_PROXY_FLAG: &str = "--entry-trusted-proxy";

/// The dev/test override of the role `<data>/role.json` names (`hub` or `node`).
///
/// Not a deployment fact: the role is a deliberate operator instruction persisted in the private
/// role file. There is no environment variable that designates a role.
pub const ROLE_FLAG: &str = "--role";

/// The file the hub role and its deployment facts are persisted in, under `<data>`.
///
/// The operator writes it; the app refuses a file that is not private to its owner, because it
/// names the hub entry and the control deployment facts. Absent means this device is a node.
pub const ROLE_FILE: &str = "role.json";

/// The flag naming the epoch subkey seed file (dev/test override of `control.subkey_key_file`).
pub const SUBKEY_KEY_FILE_FLAG: &str = "--subkey-key-file";

/// The flag naming the epoch subkey certificate file (dev/test override).
pub const SUBKEY_CERTIFICATE_FILE_FLAG: &str = "--subkey-certificate-file";

/// The flag naming the workspace root anchor public key file (dev/test override of
/// `control.root_public_key_file`, and the operator flag the deploy unit may pass).
///
/// A hub-only fact: on a node it is a configuration error like the entry and subkey flags. The
/// file holds one 64-lowercase-hex Ed25519 public key (optional trailing newline); when the
/// build pins a real key too, the two must agree.
pub const ROOT_PUBLIC_KEY_FILE_FLAG: &str = "--root-public-key-file";

/// The flag naming the accepted revocation floor (dev/test override of `control.min_epoch`).
pub const SUBKEY_MIN_EPOCH_FLAG: &str = "--subkey-min-epoch";

/// The one-shot flag that binds an existing control store to this hub's node id and exits.
///
/// A hub move step, never a serving flag: `summrise-device --designate-hub --data <data>`.
pub const DESIGNATE_HUB_FLAG: &str = "--designate-hub";

/// The environment flag that lets this device dial a peer over the mesh (P5-2). Off unless `1`.
///
/// It is an environment variable rather than a command-line flag because it gates one caller-side
/// capability, not a deployment fact: the dialing session reuses the broker, relay and identity the
/// mesh flags already name. Off is byte-for-byte today's serving link.
pub const P5_DIAL_FLAG: &str = "SUMMRISE_P5_DIAL";

/// The file `--install-service` / `run` persist the remote link into, under `<data>`.
///
/// The SCM starts the app from a fixed argv and its environment is not settable from
/// `--install-service`, so a supervised install must carry the console's facts (url, token file)
/// and the mesh's (broker, relay, STUN reflector) in a file the app can find from `--data`. The
/// name is the one the file has always had; it now carries both. The launcher writes it with mode
/// 0600 (Unix); the app refuses a looser one.
pub const CONSOLE_FILE: &str = "console.json";

/// The console's old port, and the one it moved to on 2026-11-04.
pub const OLD_CONSOLE_PORT: u16 = 19_000;
/// Where the console listens since 2026-11-04.
pub const CONSOLE_PORT: u16 = 7_736;
