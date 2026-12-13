//! The persisted device files: `<data>/console.json` and `<data>/entry.json`.
//!
//! Both are read here, after the command line and environment have spoken, for every fact those
//! direct instructions did not name. A file that exists must be private to its owner on Unix
//! (0600); anything looser, half-named or unparseable is a typed refusal rather than a silently
//! closed remote path.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use super::flags::reconcile_endpoints;
use super::{
    Config, ConfigError, CONSOLE_FILE, CONSOLE_PORT, ENTRY_FILE, MESH_BROKERS_FLAG,
    MESH_BROKER_FLAG, MESH_RELAYS_FLAG, OLD_CONSOLE_PORT,
};

/// A console URL written before the 2026-11-04 move, in this build's port.
///
/// A one-release migration, deliberately narrow: only the exact old port is rewritten, and only
/// when it appears as `:<port>` — a host, a path or a token that happens to contain those digits
/// is left alone.
fn migrate_console_url(url: &str) -> Option<String> {
    let old = format!(":{OLD_CONSOLE_PORT}");
    if !url.contains(&old) {
        return None;
    }
    Some(url.replace(&old, &format!(":{CONSOLE_PORT}")))
}

impl Config {
    /// Read `<data>/console.json` for every feature its own flag and environment did not name.
    ///
    /// Absent is the normal standalone case and a no-op. Anything else is loud: a link that parses
    /// but names a world-readable credential file, half a console pair, a relay with no broker, or
    /// no fact at all, is a device that would otherwise serve with a remote path silently closed —
    /// the failure mode the whole file exists to remove. A feature named by a flag (or by the
    /// environment) is left alone, and the file's facts for the *other* feature still apply.
    pub fn resolve_console_file(&mut self) -> Result<(), ConfigError> {
        // A feature the operator named on the command line (or in the environment) is an explicit
        // instruction and the file is not consulted for it. The file is still read when the
        // *other* feature needs it: one install step persists both, and naming one does not name
        // the other.
        let console_named = self.console_url.is_some() || self.console_token_file.is_some();
        let mesh_named = self.mesh_broker.is_some();
        let files_named = self.files_shared_root.is_some();
        if console_named && mesh_named && files_named {
            return Ok(());
        }
        let path = self.data.join(CONSOLE_FILE);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(ConfigError::ConsoleFile {
                    path,
                    detail: error.to_string(),
                })
            }
        };
        if !metadata.is_file() {
            return Err(ConfigError::ConsoleFile {
                path,
                detail: "not a regular file".to_owned(),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(ConfigError::ConsoleFile {
                    path,
                    detail: format!(
                        "mode {mode:04o}; it names the console credential file and must be 0600"
                    ),
                });
            }
        }
        let text = fs::read_to_string(&path).map_err(|error| ConfigError::ConsoleFile {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        let link: ConsoleLinkFile =
            serde_json::from_str(&text).map_err(|error| ConfigError::ConsoleFile {
                path: path.clone(),
                detail: error.to_string(),
            })?;

        if !console_named {
            match (&link.url, &link.token_file) {
                (None, None) => {}
                (Some(url), Some(token_file)) => {
                    if url.trim().is_empty() {
                        return Err(ConfigError::ConsoleFile {
                            path: path.clone(),
                            detail: "the url is empty".to_owned(),
                        });
                    }
                    if token_file.as_os_str().is_empty() {
                        return Err(ConfigError::ConsoleFile {
                            path: path.clone(),
                            detail: "the token_file is empty".to_owned(),
                        });
                    }
                    self.console_url = Some(url.clone());
                    self.console_token_file = Some(token_file.clone());
                    self.console_allow_plaintext = link.allow_plaintext;
                    // 2026-11-04: the console moved from 19000 to 7736. A device enrolled before
                    // the move still names the old port in this file and has no other way to learn
                    // the new one, so the link is migrated here — once — instead of retrying a dead
                    // port forever. Best effort: a data directory that refuses the write must not
                    // stop the link this start.
                    if let Some(migrated) = migrate_console_url(url) {
                        self.console_url = Some(migrated.clone());
                        let _ = fs::write(&path, text.replace(url.as_str(), &migrated));
                    }
                }
                _ => {
                    return Err(ConfigError::ConsoleFile {
                        path: path.clone(),
                        detail: "names one console fact without the other".to_owned(),
                    })
                }
            }
        }

        if !mesh_named {
            let file_brokers = reconcile_endpoints(
                link.mesh_broker.clone(),
                link.mesh_brokers.clone(),
                MESH_BROKERS_FLAG,
            )
            .map_err(|error| ConfigError::ConsoleFile {
                path: path.clone(),
                detail: error.to_string(),
            })?;
            let file_relays = reconcile_endpoints(
                link.mesh_relay.clone(),
                link.mesh_relays.clone(),
                MESH_RELAYS_FLAG,
            )
            .map_err(|error| ConfigError::ConsoleFile {
                path: path.clone(),
                detail: error.to_string(),
            })?;
            match (&file_brokers, &file_relays, &link.mesh_stun) {
                (None, None, None) => {}
                (Some(broker), relay, stun) => {
                    if broker.trim().is_empty() {
                        return Err(ConfigError::ConsoleFile {
                            path: path.clone(),
                            detail: "the mesh_broker is empty".to_owned(),
                        });
                    }
                    if relay
                        .as_deref()
                        .is_some_and(|relay| relay.trim().is_empty())
                    {
                        return Err(ConfigError::ConsoleFile {
                            path: path.clone(),
                            detail: "the mesh_relay is empty".to_owned(),
                        });
                    }
                    if stun.as_deref().is_some_and(|stun| stun.trim().is_empty()) {
                        return Err(ConfigError::ConsoleFile {
                            path: path.clone(),
                            detail: "the mesh_stun is empty".to_owned(),
                        });
                    }
                    for (name, pin) in [
                        ("mesh_broker_pin", link.mesh_broker_pin.as_deref()),
                        ("mesh_broker_pin_next", link.mesh_broker_pin_next.as_deref()),
                    ] {
                        if pin.is_some_and(|pin| pin.trim().is_empty()) {
                            return Err(ConfigError::ConsoleFile {
                                path: path.clone(),
                                detail: format!("the {name} is empty"),
                            });
                        }
                    }
                    self.mesh_broker = Some(broker.clone());
                    self.mesh_relay = relay.clone();
                    self.mesh_stun = stun.clone();
                    if self.mesh_broker_pin.is_none() {
                        self.mesh_broker_pin = link.mesh_broker_pin.clone();
                    }
                    if self.mesh_broker_pin_next.is_none() {
                        self.mesh_broker_pin_next = link.mesh_broker_pin_next.clone();
                    }
                    self.mesh_broker_allow_insecure |= link.mesh_broker_allow_insecure;
                }
                // The same rule the command line enforces: a relay is the floor a rendezvous
                // leads to, and a STUN reflector only names the address the rendezvous
                // publishes. Neither can stand without a broker.
                (None, _, _) => {
                    return Err(ConfigError::ConsoleFile {
                        path: path.clone(),
                        detail: format!(
                            "names a mesh_relay or mesh_stun but no mesh_broker \
                             ({MESH_BROKER_FLAG})"
                        ),
                    })
                }
            }
        }

        if !files_named {
            if let Some(root) = &link.files_shared_root {
                if root.as_os_str().is_empty() {
                    return Err(ConfigError::ConsoleFile {
                        path: path.clone(),
                        detail: "the files_shared_root is empty".to_owned(),
                    });
                }
                self.files_shared_root = Some(root.clone());
            }
        }

        if link.url.is_none()
            && link.token_file.is_none()
            && link.mesh_broker.is_none()
            && link.mesh_brokers.is_none()
            && link.mesh_relay.is_none()
            && link.mesh_relays.is_none()
            && link.mesh_stun.is_none()
            && link.files_shared_root.is_none()
        {
            return Err(ConfigError::ConsoleFile {
                path,
                detail: "names neither the console (url, token_file), the mesh (mesh_broker, \
                         mesh_relay, mesh_stun) nor a files_shared_root"
                    .to_owned(),
            });
        }
        Ok(())
    }

    /// Read `<data>/entry.json` for every entry door fact the `--entry-*` flags did not name.
    ///
    /// Absent is the normal case and a no-op: the door stays off. A file that exists must be
    /// private (0600 on Unix, a protected DACL on Windows) because it names the certificate and
    /// key of a public listener. Flags win over the file fact by fact, so a development override
    /// does not have to restate the whole door.
    pub fn resolve_entry_file(&mut self) -> Result<(), ConfigError> {
        let path = self.data.join(ENTRY_FILE);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: error.to_string(),
                })
            }
        };
        if !metadata.is_file() {
            return Err(ConfigError::EntryFile {
                path,
                detail: "not a regular file".to_owned(),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: format!(
                        "mode {mode:04o}; it names the entry door's certificate and key and must \
                         be 0600"
                    ),
                });
            }
        }
        #[cfg(windows)]
        {
            summrise_winsec::verify(&path).map_err(|detail| ConfigError::EntryFile {
                path: path.clone(),
                detail,
            })?;
        }
        let text = fs::read_to_string(&path).map_err(|error| ConfigError::EntryFile {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        let file: EntryDoorFile =
            serde_json::from_str(&text).map_err(|error| ConfigError::EntryFile {
                path: path.clone(),
                detail: error.to_string(),
            })?;
        if self.entry.public_bind.is_none() {
            if let Some(bind) = &file.public_bind {
                self.entry.public_bind =
                    Some(bind.parse().map_err(|_| ConfigError::EntryFile {
                        path: path.clone(),
                        detail: format!("public_bind '{bind}' is not an address:port"),
                    })?);
            }
        }
        if self.entry.tls_cert_file.is_none() {
            self.entry.tls_cert_file = file.tls_cert_file;
        }
        if self.entry.tls_key_file.is_none() {
            self.entry.tls_key_file = file.tls_key_file;
        }
        if self.entry.allowed_hosts.is_empty() {
            self.entry.allowed_hosts = file.allowed_hosts;
        }
        if self.entry.trusted_proxy.is_none() {
            if let Some(proxy) = &file.trusted_proxy {
                self.entry.trusted_proxy =
                    Some(proxy.parse().map_err(|_| ConfigError::EntryFile {
                        path: path.clone(),
                        detail: format!("trusted_proxy '{proxy}' is not an IP address"),
                    })?);
            }
        }
        if self.entry.control_plane.is_none() {
            self.entry.control_plane = file.control_plane;
        }
        for host in &self.entry.allowed_hosts {
            if host.trim().is_empty() {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: "allowed_hosts names an empty host".to_owned(),
                });
            }
        }
        self.entry.allowed_hosts = self
            .entry
            .allowed_hosts
            .iter()
            .map(|host| host.trim().to_ascii_lowercase())
            .collect();
        Ok(())
    }
}

/// The shape the launcher persists at `<data>/console.json`.
///
/// The file keeps its name and now carries both remote facts a supervised install cannot put on
/// the service's argv: the console's and the mesh's. Every field is optional, because an install
/// may have one, the other, or both, and the launcher omits what it did not write.
///
/// `deny_unknown_fields`: a field this build does not understand is a link written by a newer
/// launcher, and silently ignoring it would arm a channel with a fact the operator did not choose.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsoleLinkFile {
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    allow_plaintext: bool,
    #[serde(default)]
    token_file: Option<PathBuf>,
    #[serde(default)]
    mesh_broker: Option<String>,
    #[serde(default)]
    mesh_brokers: Option<String>,
    #[serde(default)]
    mesh_relay: Option<String>,
    #[serde(default)]
    mesh_relays: Option<String>,
    #[serde(default)]
    mesh_stun: Option<String>,
    /// The broker's pinned key (64 hex), trusted instead of a CA.
    #[serde(default)]
    mesh_broker_pin: Option<String>,
    /// The broker's next pin, trusted during a rotation.
    #[serde(default)]
    mesh_broker_pin_next: Option<String>,
    /// Whether plaintext HTTP to a non-local broker is explicitly allowed.
    #[serde(default)]
    mesh_broker_allow_insecure: bool,
    /// A second files root the operator configured, e.g. `H:\\tmp`.
    #[serde(default)]
    files_shared_root: Option<PathBuf>,
}

/// The shape an operator writes at `<data>/entry.json`.
///
/// `deny_unknown_fields`: a field this build does not understand is a door configuration written
/// by a newer build, and ignoring it would start a public listener with a fact the operator did
/// choose silently dropped.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryDoorFile {
    #[serde(default)]
    public_bind: Option<String>,
    #[serde(default)]
    tls_cert_file: Option<PathBuf>,
    #[serde(default)]
    tls_key_file: Option<PathBuf>,
    #[serde(default)]
    allowed_hosts: Vec<String>,
    #[serde(default)]
    trusted_proxy: Option<String>,
    /// The control-plane peer the entry asks for its two bootstrap calls (C3-3).
    #[serde(default)]
    control_plane: Option<String>,
}

/// The mesh broker record a registration answer may deliver.
///
/// The console's workspace is the provisioning source: an admin writes the record once, and a
/// device enrolled afterwards receives it here instead of a per-device pin flag. Absent means the
/// workspace has no record, and the file the device already has is left alone.
#[derive(Debug, Deserialize)]
pub(crate) struct MeshDelivery {
    pub(crate) broker: String,
    #[serde(default)]
    pub(crate) pins: Vec<String>,
}

/// Merge a delivered mesh record into the console link, replacing the three mesh keys as one.
///
/// A delivery replaces `mesh_broker`, `mesh_broker_pin` and `mesh_broker_pin_next` together: a
/// record with no pins removes a stale pin, because a leftover pin beside a plaintext broker would
/// make the app refuse to start. An absent delivery preserves every mesh fact the file has - an
/// older console must not erase a pin an operator put there. The broker and pins are shape-checked
/// here; the runtime's own validation stays the authority on whether the pair is usable.
pub(crate) fn merge_mesh_delivery(
    link: &mut serde_json::Map<String, serde_json::Value>,
    delivery: Option<&MeshDelivery>,
) -> Result<(), String> {
    let Some(delivery) = delivery else {
        return Ok(());
    };
    let broker = delivery.broker.trim();
    if broker.is_empty() {
        return Err("the delivered mesh broker is empty".to_owned());
    }
    if delivery.pins.len() > 2 {
        return Err("the delivered mesh names more than two pins".to_owned());
    }
    for pin in &delivery.pins {
        if pin.len() != 64 || !pin.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("a delivered mesh pin is not 64 hex characters".to_owned());
        }
    }
    if delivery.pins.len() == 2 && delivery.pins[0] == delivery.pins[1] {
        return Err("the delivered mesh names one pin twice".to_owned());
    }
    link.insert(
        "mesh_broker".to_owned(),
        serde_json::Value::String(broker.to_owned()),
    );
    for (key, pin) in [
        ("mesh_broker_pin", delivery.pins.first()),
        ("mesh_broker_pin_next", delivery.pins.get(1)),
    ] {
        match pin {
            Some(pin) => {
                link.insert(key.to_owned(), serde_json::Value::String(pin.clone()));
            }
            None => {
                link.remove(key);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::super::{ENTRY_BIND_FLAG, ENTRY_HOST_FLAG};
    use super::*;

    /// The launcher persists `--console-url` / `--console-token-file` as `<data>/console.json`; the
    /// app, started by the SCM with no console flags and no `SUMMRISE_CONSOLE_*` environment, reads
    /// that file. This is what makes the console armable without starting a second instance.
    #[test]
    fn a_console_link_file_arms_a_supervised_install() {
        let dir = crate::test_support::TempDir::new("console-link");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let token_file = data.join("console-token.json");
        std::fs::write(
            data.join(super::CONSOLE_FILE),
            format!(
                r#"{{"url":"https://console.example.test","token_file":{}}}"#,
                serde_json::json!(token_file.to_string_lossy())
            ),
        )
        .expect("the launcher's console link is written");
        // The launcher writes 0600; the test must too, or the app's own mode check (covered below)
        // refuses this fixture before it reaches the assertion.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                data.join(super::CONSOLE_FILE),
                std::fs::Permissions::from_mode(0o600),
            )
            .expect("the fixture mode is settable");
        }

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the supervised command line parses");

        config
            .resolve_console_file()
            .expect("the persisted console link is readable");

        assert_eq!(
            config.console_url.as_deref(),
            Some("https://console.example.test")
        );
        assert_eq!(
            config.console_token_file.as_deref(),
            Some(token_file.as_path())
        );
    }

    /// A supervised install's mesh facts live in the same persisted file as the console's: the
    /// SCM's fixed argv cannot carry them either, and the file is the one path that can.
    #[test]
    fn a_supervised_install_reads_the_mesh_facts_from_the_persisted_link() {
        let dir = crate::test_support::TempDir::new("link-mesh");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"mesh_broker":"http://127.0.0.1:8080","mesh_relay":"127.0.0.1:9000","mesh_stun":"203.0.113.10:3478"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the supervised command line parses");
        config
            .resolve_console_file()
            .expect("the persisted link is readable");

        assert_eq!(config.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(config.mesh_relay.as_deref(), Some("127.0.0.1:9000"));
        assert_eq!(
            config.mesh_stun.as_deref(),
            Some("203.0.113.10:3478"),
            "the STUN reflector is a mesh fact the file can carry"
        );
        assert_eq!(
            (config.console_url, config.console_token_file),
            (None, None),
            "a mesh-only install arms no console"
        );
    }

    #[test]
    fn the_persisted_link_carries_a_broker_and_relay_set() {
        let dir = crate::test_support::TempDir::new("link-mesh-set");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"mesh_brokers":"http://127.0.0.1:8080,http://127.0.0.1:8081","mesh_relays":"127.0.0.1:9000,127.0.0.1:9001"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the supervised command line parses");
        config
            .resolve_console_file()
            .expect("the persisted link is readable");

        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:8080,http://127.0.0.1:8081")
        );
        assert_eq!(
            config.mesh_relay.as_deref(),
            Some("127.0.0.1:9000,127.0.0.1:9001")
        );
    }

    #[test]
    fn a_supervised_install_reads_the_files_shared_root_from_the_link() {
        let dir = crate::test_support::TempDir::new("link-files-shared");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(&data, r#"{"files_shared_root":"/srv/summrise/shared"}"#);

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the supervised command line parses");
        config
            .resolve_console_file()
            .expect("the persisted files root is readable");

        assert_eq!(
            config.files_shared_root.as_deref(),
            Some(std::path::Path::new("/srv/summrise/shared")),
            "a supervised install can carry the second root without an environment variable"
        );
    }

    #[test]
    fn a_mesh_flag_beats_the_persisted_mesh_facts() {
        let dir = crate::test_support::TempDir::new("link-mesh-precedence");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"mesh_broker":"http://persisted.example.test:8080","mesh_relay":"10.0.0.9:9000","mesh_stun":"203.0.113.10:3478"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
                MESH_BROKER_FLAG,
                "http://127.0.0.1:9090",
            ],
            &[],
        )
        .expect("the command line parses");
        config
            .resolve_console_file()
            .expect("the persisted link is readable for the facts the flag did not name");

        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:9090"),
            "the operator's flag is the instruction; the file is the fallback"
        );
        assert_eq!(
            config.mesh_relay, None,
            "the file's relay is not grafted onto a broker the operator named"
        );
        assert_eq!(
            config.mesh_stun, None,
            "the file's reflector is not grafted onto a broker the operator named either"
        );
    }

    #[test]
    fn a_mesh_environment_beats_the_persisted_mesh_facts() {
        let dir = crate::test_support::TempDir::new("link-mesh-env-precedence");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"mesh_broker":"http://persisted.example.test:8080","mesh_relay":"10.0.0.9:9000","mesh_stun":"203.0.113.10:3478"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[
                ("SUMMRISE_MESH_BROKER", "http://env.example.test:8080"),
                ("SUMMRISE_MESH_RELAY", "10.0.0.8:9000"),
                ("SUMMRISE_MESH_STUN", "203.0.113.20:3478"),
            ],
        )
        .expect("the environment supplies every mesh fact");
        config
            .resolve_console_file()
            .expect("the file is not consulted for a feature the environment named");

        assert_eq!(
            (
                config.mesh_broker.as_deref(),
                config.mesh_relay.as_deref(),
                config.mesh_stun.as_deref(),
            ),
            (
                Some("http://env.example.test:8080"),
                Some("10.0.0.8:9000"),
                Some("203.0.113.20:3478")
            ),
            "the environment is the operator's instruction and wins over a previous install's file"
        );
    }

    #[test]
    fn a_persisted_relay_without_a_broker_is_refused() {
        let dir = crate::test_support::TempDir::new("link-mesh-half");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(&data, r#"{"mesh_relay":"127.0.0.1:9000"}"#);

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the command line parses");

        let error = config
            .resolve_console_file()
            .expect_err("a relay with no rendezvous can never be reached");
        assert!(
            error.to_string().contains(MESH_BROKER_FLAG),
            "the refusal names the flag that would fix it: {error}"
        );
    }

    #[test]
    fn a_persisted_stun_without_a_broker_is_refused() {
        let dir = crate::test_support::TempDir::new("link-mesh-stun-half");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(&data, r#"{"mesh_stun":"203.0.113.10:3478"}"#);

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the command line parses");

        let error = config
            .resolve_console_file()
            .expect_err("a reflection with nowhere to publish it is a half-fact");
        assert!(
            error.to_string().contains(MESH_BROKER_FLAG),
            "the refusal names the flag that would fix it: {error}"
        );
    }

    #[test]
    fn an_empty_persisted_stun_is_refused() {
        let dir = crate::test_support::TempDir::new("link-mesh-stun-empty");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"mesh_broker":"http://127.0.0.1:8080","mesh_stun":"  "}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the command line parses");

        let error = config
            .resolve_console_file()
            .expect_err("an empty reflector is a broken install, not an absent one");
        assert!(
            error.to_string().contains("mesh_stun is empty"),
            "the refusal names the field: {error}"
        );
    }

    #[test]
    fn a_link_that_names_neither_console_nor_mesh_is_refused() {
        let dir = crate::test_support::TempDir::new("link-empty");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(&data, "{}");

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .expect("the command line parses");

        let error = config
            .resolve_console_file()
            .expect_err("a link file with no fact in it is a broken install");
        assert!(
            error.to_string().contains("neither"),
            "the refusal says what is missing: {error}"
        );
    }

    /// Write a link fixture the way the launcher does: owner-only, or the mode check refuses it
    /// before the content is read.
    fn write_link_fixture(data: &std::path::Path, json: &str) {
        let path = data.join(super::CONSOLE_FILE);
        std::fs::write(&path, json).expect("the link fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture mode is settable");
        }
    }

    #[test]
    fn a_missing_console_link_file_leaves_the_console_off() {
        let dir = crate::test_support::TempDir::new("console-link-absent");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .unwrap();

        config
            .resolve_console_file()
            .expect("an absent console link is not an error");

        assert_eq!(config.console_url, None);
        assert_eq!(config.console_token_file, None);
        assert_eq!(
            (config.mesh_broker, config.mesh_relay, config.mesh_stun),
            (None, None, None),
            "an absent link leaves the mesh off too: no file is no change"
        );
    }

    /// A group- or world-readable link names a credential file; refuse it rather than arm a channel
    /// whose token path anyone on the box can rewrite.
    #[cfg(unix)]
    #[test]
    fn a_console_link_file_that_is_not_owner_only_is_refused() {
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::test_support::TempDir::new("console-link-mode");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        let path = data.join(super::CONSOLE_FILE);
        std::fs::write(
            &path,
            r#"{"url":"https://console.example.test","token_file":"console-token.json"}"#,
        )
        .expect("the launcher's console link is written");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("the fixture mode is settable");

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
            ],
            &[],
        )
        .unwrap();

        let error = config
            .resolve_console_file()
            .expect_err("a 0644 console link must be refused");

        let text = error.to_string();
        assert!(text.contains("0644"), "the refusal names the mode: {text}");
        assert!(text.contains("0600"), "the refusal names the rule: {text}");
        assert_eq!(config.console_url, None);
    }

    #[test]
    fn a_console_flag_beats_the_persisted_link() {
        let dir = crate::test_support::TempDir::new("console-link-precedence");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"url":"https://persisted.example.test","token_file":"persisted-token.json"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
                "--console-url",
                "https://flag.example.test",
                "--console-token-file",
                "/tmp/flag-token.json",
            ],
            &[],
        )
        .unwrap();

        config
            .resolve_console_file()
            .expect("a complete pair is left alone");

        assert_eq!(
            config.console_url.as_deref(),
            Some("https://flag.example.test")
        );
        assert_eq!(
            config.console_token_file.as_deref(),
            Some(std::path::Path::new("/tmp/flag-token.json"))
        );
    }

    #[cfg(unix)]
    fn entry_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-entry-config-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    /// **A PUBLIC DOOR'S CONFIGURATION FILE IS A PRIVATE FACT.** It names the certificate and key,
    /// so a mode any other user can read is refused by name, exactly like the console link.
    #[cfg(unix)]
    #[test]
    fn the_entry_config_file_must_be_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("private");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(
            &path,
            r#"{"public_bind":"127.0.0.1:7738","tls_cert_file":"leaf.pem","tls_key_file":"leaf-key.pem","allowed_hosts":["9vh.summrise.internal"]}"#,
        )
        .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("a world-readable file");

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
            ],
            &[],
        )
        .expect("the command line is valid");
        let error = config
            .resolve_entry_file()
            .expect_err("a world-readable entry file is refused");
        assert!(matches!(error, ConfigError::EntryFile { .. }), "{error:?}");
        assert!(error.to_string().contains("0600"), "{error}");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        config.resolve_entry_file().expect("0600 is private");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:7738".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["9vh.summrise.internal".to_owned()]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Flags win over the file fact by fact: a development override does not restate the door.
    #[cfg(unix)]
    #[test]
    fn the_entry_flags_win_over_the_file_fact_by_fact() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("flags");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(
            &path,
            r#"{"public_bind":"0.0.0.0:7738","tls_cert_file":"file-leaf.pem","tls_key_file":"file-key.pem","allowed_hosts":["File.Host"],"trusted_proxy":"100.85.163.159"}"#,
        )
        .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
                ENTRY_BIND_FLAG,
                "127.0.0.1:9000",
                ENTRY_HOST_FLAG,
                "Flag.Host",
            ],
            &[],
        )
        .expect("the command line is valid");
        config.resolve_entry_file().expect("the file is read");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:9000".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["flag.host".to_owned()],
            "the flag's list wins and is normalized"
        );
        // Facts the flags did not name still come from the file.
        assert_eq!(
            config.entry.tls_cert_file,
            Some(PathBuf::from("file-leaf.pem"))
        );
        assert_eq!(
            config.entry.tls_key_file,
            Some(PathBuf::from("file-key.pem"))
        );
        assert_eq!(
            config.entry.trusted_proxy,
            Some("100.85.163.159".parse().expect("an address"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file with no `public_bind` is a door that stays off; its other facts are read but unused.
    #[cfg(unix)]
    #[test]
    fn an_entry_file_without_public_bind_leaves_the_door_off() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("off");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(&path, r#"{"allowed_hosts":["9vh.summrise.internal"]}"#)
            .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
            ],
            &[],
        )
        .expect("the command line is valid");
        config.resolve_entry_file().expect("the file is read");
        assert_eq!(config.entry.public_bind, None, "no bind, no door");
        std::fs::remove_dir_all(&dir).ok();
    }
}
