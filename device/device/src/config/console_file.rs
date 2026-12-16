//! The persisted deployment link file: `<data>/console.json`.
//!
//! Read here, after the command line and environment have spoken, for the mesh and files facts
//! those direct instructions did not name, and for the hub origin. A file that exists must be
//! private to its owner on Unix (0600); anything looser, half-named or unparseable is a typed
//! refusal rather than a silently closed remote path. The entry door's own file is read in the
//! `entry_file` submodule.
//!
//! S5 P4 retired the device→console link: the `url` member is read only as the hub origin, and the
//! legacy `token_file` / `allow_plaintext` members an older deployment link may still carry are
//! tolerated and ignored (no console credential is read from them; the enrollment credential file
//! is read by the console-free loader at boot). No console URL or token flag or environment
//! variable exists any more.

use std::fs;

use serde::Deserialize;

use super::flags::reconcile_endpoints;
use super::{
    Config, ConfigError, CONSOLE_FILE, MESH_BROKERS_FLAG, MESH_BROKER_FLAG, MESH_RELAYS_FLAG,
};

impl Config {
    /// Read `<data>/console.json` for every deployment fact its own flag and environment did not
    /// name: the hub origin (`url`, read as the hub origin only) and the mesh/files facts.
    ///
    /// Absent is the normal standalone case and a no-op. Anything else is loud: a link that parses
    /// but is world-readable, names a relay with no broker, or names no fact at all, is a device
    /// that would otherwise serve with a remote path silently closed — the failure mode the whole
    /// file exists to remove. A feature named by a flag (or by the environment) is left alone, and
    /// the file's facts for the *other* feature still apply.
    pub fn resolve_console_file(&mut self) -> Result<(), ConfigError> {
        // A feature the operator named on the command line (or in the environment) is an explicit
        // instruction and the file is not consulted for it. The file is still read when the
        // *other* feature needs it: one install step persists both, and naming one does not name
        // the other. There is no flag for the hub origin, so only mesh/files can be pre-named.
        let mesh_named = self.mesh_broker.is_some();
        let files_named = self.files_shared_root.is_some();
        if mesh_named && files_named && self.hub_origin.is_some() {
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
                    detail: format!("mode {mode:04o}; it names deployment facts and must be 0600"),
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

        if self.hub_origin.is_none() {
            if let Some(url) = &link.url {
                if url.trim().is_empty() {
                    return Err(ConfigError::ConsoleFile {
                        path: path.clone(),
                        detail: "the url is empty".to_owned(),
                    });
                }
                // The deployment link's `url` is the hub entry origin this machine enrolled
                // through; it is never dialed as a console channel (there is none).
                self.hub_origin = Some(url.clone());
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
            && link.mesh_broker.is_none()
            && link.mesh_brokers.is_none()
            && link.mesh_relay.is_none()
            && link.mesh_relays.is_none()
            && link.mesh_stun.is_none()
            && link.files_shared_root.is_none()
        {
            return Err(ConfigError::ConsoleFile {
                path,
                detail: "names neither the hub origin (url), the mesh (mesh_broker, \
                         mesh_relay, mesh_stun) nor a files_shared_root"
                    .to_owned(),
            });
        }
        Ok(())
    }
}

/// The shape the launcher and enrollment persist at `<data>/console.json`.
///
/// The file keeps its name and carries the deployment facts a supervised install cannot put on the
/// service's argv: the hub origin (`url`), the mesh's (rendezvous broker, relay floor, STUN
/// reflector, pins) and a second files root. Every field is optional, because an install may have
/// one, the other, or both, and the launcher omits what it did not write.
///
/// The legacy console-link members (`token_file`, `allow_plaintext`) are accepted and ignored: an
/// older deployment link still parses, and no console credential is read from it (S5 P4; the
/// enrollment credential file is read by the console-free loader at boot, and C5e removes both).
///
/// `deny_unknown_fields`: a field this build does not understand is a link written by a newer
/// launcher, and silently ignoring it would arm a remote path with a fact the operator did not
/// choose.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsoleLinkFile {
    /// The hub entry origin this machine was enrolled through, when the link names one.
    #[serde(default)]
    url: Option<String>,
    /// Ignored legacy console-link member: tolerated so an old deployment link still loads.
    #[serde(default, rename = "allow_plaintext")]
    _legacy_allow_plaintext: bool,
    /// Ignored legacy console-link member: tolerated so an old deployment link still loads.
    #[serde(default, rename = "token_file")]
    _legacy_token_file: Option<std::path::PathBuf>,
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
    files_shared_root: Option<std::path::PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::*;

    /// S5 P4: the persisted deployment link's `url` is read as the hub origin, not as a console
    /// channel. The legacy console members an old link may still carry (`token_file`,
    /// `allow_plaintext`) are tolerated and ignored, and no console credential is read from them.
    #[test]
    fn a_deployment_link_file_reads_the_hub_origin_and_ignores_legacy_console_members() {
        let dir = crate::test_support::TempDir::new("deployment-link");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"url":"https://hub.example.test","allow_plaintext":true,"token_file":"/old/console-token.json"}"#,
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
            .expect("the persisted deployment link is readable");

        assert_eq!(
            config.hub_origin.as_deref(),
            Some("https://hub.example.test"),
            "the link's url is the hub origin"
        );
        assert_eq!(
            (config.mesh_broker, config.mesh_relay, config.mesh_stun),
            (None, None, None),
            "a link without mesh facts arms no mesh"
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
            config.hub_origin, None,
            "a mesh-only install names no hub origin"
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
    fn a_link_that_names_no_fact_is_refused() {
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
    fn a_missing_deployment_link_leaves_the_hub_origin_unset() {
        let dir = crate::test_support::TempDir::new("deployment-link-absent");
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
            .expect("an absent deployment link is not an error");

        assert_eq!(config.hub_origin, None);
        assert_eq!(
            (config.mesh_broker, config.mesh_relay, config.mesh_stun),
            (None, None, None),
            "an absent link leaves the mesh off too: no file is no change"
        );
    }

    /// An old console.json that carried only the console pair names no surviving fact any more:
    /// the token file is ignored, so a link with no `url`, mesh or files fact is refused rather
    /// than silently armed as a console channel.
    #[test]
    fn a_token_file_only_legacy_link_is_refused() {
        let dir = crate::test_support::TempDir::new("legacy-token-only");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(&data, r#"{"token_file":"/old/console-token.json"}"#);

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
            .expect_err("a link with no surviving fact is a broken install");
        assert!(
            error.to_string().contains("neither"),
            "the refusal says what is missing: {error}"
        );
        assert_eq!(config.hub_origin, None);
    }

    /// A group- or world-readable link names deployment facts; refuse it rather than read a file
    /// anyone on the box can rewrite.
    #[cfg(unix)]
    #[test]
    fn a_deployment_link_file_that_is_not_owner_only_is_refused() {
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
            .expect_err("a 0644 deployment link must be refused");

        let text = error.to_string();
        assert!(text.contains("0644"), "the refusal names the mode: {text}");
        assert!(text.contains("0600"), "the refusal names the rule: {text}");
        assert_eq!(config.hub_origin, None);
    }

    /// S5 P4: no console flag exists any more to beat the persisted link, and the link's `url`
    /// cannot be overridden by an environment variable either. The persisted `url` is the only hub
    /// origin source; a mesh flag still wins for the mesh facts it names.
    #[test]
    fn no_console_link_input_exists_to_override_the_persisted_url() {
        let dir = crate::test_support::TempDir::new("deployment-link-precedence");
        let data = dir.join("data");
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        write_link_fixture(
            &data,
            r#"{"url":"https://persisted.example.test","mesh_broker":"http://persisted.example.test:8080"}"#,
        );

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                data.to_str().expect("the fixture path is UTF-8"),
                "--mesh-broker",
                "http://127.0.0.1:9090",
            ],
            &[("SUMMRISE_CONSOLE_URL", "https://env.example.test")],
        )
        .expect("the command line parses");

        config
            .resolve_console_file()
            .expect("the persisted link is readable for the facts the flag did not name");

        assert_eq!(
            config.hub_origin.as_deref(),
            Some("https://persisted.example.test"),
            "the persisted url is the hub origin; the retired env name is not read"
        );
        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:9090"),
            "the mesh flag still beats the persisted mesh fact"
        );
    }
}
