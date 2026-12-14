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

/// The flag naming the entry door's public bind address (for example `0.0.0.0:7738`).
///
/// Absent means the door is off: no certificate is read, no identity is loaded and no listener is
/// created. It is a flag and a file fact, never an environment variable, because a public listener
/// should be a deliberate operator instruction.
pub const ENTRY_BIND_FLAG: &str = "--entry-bind";

/// The flag naming the entry door's PEM certificate chain (leaf first).
pub const ENTRY_CERT_FLAG: &str = "--entry-cert";

/// The flag naming the entry door's PEM private key.
pub const ENTRY_KEY_FLAG: &str = "--entry-key";

/// The flag naming one allowed `Host` value for the entry door; it may repeat.
pub const ENTRY_HOST_FLAG: &str = "--entry-host";

/// The flag naming the one proxy address whose forwarded identity headers the door believes.
pub const ENTRY_TRUSTED_PROXY_FLAG: &str = "--entry-trusted-proxy";

/// The flag naming an operator-supplied page directory for the entry door.
pub const ENTRY_PAGE_DIR_FLAG: &str = "--entry-page-dir";

/// The flag naming the control-plane peer the entry asks for its bootstrap calls (C3-3).
pub const ENTRY_CONTROL_PLANE_FLAG: &str = "--entry-control-plane";

/// The file the entry door's facts are persisted in, under `<data>`.
///
/// The launcher and the operator write it; the app refuses a file that is not private to its
/// owner, because it names the certificate and key of a public listener.
pub const ENTRY_FILE: &str = "entry.json";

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
