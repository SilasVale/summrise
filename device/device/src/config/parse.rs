//! Building a [`Config`] from the command line and environment, and the [`Release`] facts
//! behind it.
//!
//! Flags win over the environment, one spelling for each fact; the persisted files are the
//! last source consulted (see the `files` submodule). A missing install or data directory is
//! a typed error rather than a panic.

use std::ffi::OsString;
use std::path::PathBuf;

use summrise_release::Channel;

use crate::entry::EntryConfig;

use super::flags::{
    parse_channel, parse_ip_addr, parse_port, parse_socket_addr, reconcile_endpoints, text_value,
    Flag,
};

use super::{
    Config, ConfigError, CONSOLE_TOKEN_FLAG, CONSOLE_URL_FLAG, DEFAULT_PORT, ENTRY_BIND_FLAG,
    ENTRY_TRUSTED_PROXY_FLAG, MESH_BROKERS_FLAG, MESH_BROKER_FLAG, MESH_RELAYS_FLAG,
};

/// The release facts the running build was started from (fix design F6).
///
/// The launcher passes these on the child's argv from the signed baseline sidecar. They are the
/// single answer to "which release is this process?" — the state document and `/api/health` report
/// them, rather than each re-deriving a version from its own compile time. The channel is part of
/// the signed release identity: a canary sidecar must not be recorded as a stable install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// The release version, e.g. `2.0.3`.
    pub version: String,
    /// Lower-hex SHA-256 of the app binary the launcher installed.
    pub sha256: String,
    /// The release channel the booted sidecar names: `stable` or `canary`.
    pub channel: String,
}

impl Release {
    /// The facts of a standalone development start: this build's crate version, no digest because
    /// nothing verified a downloaded pair, and the stable channel because nothing opted in.
    pub fn standalone() -> Release {
        Release {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            sha256: String::new(),
            channel: Channel::Stable.as_str().to_owned(),
        }
    }
}

impl Config {
    /// Build the configuration from the process command line and environment.
    ///
    /// The persisted remote link is the last source consulted: an explicit flag or a `SUMMRISE_*`
    /// variable is an operator's direct instruction and must win over a file a previous install
    /// wrote, per feature.
    pub fn from_args() -> Result<Config, ConfigError> {
        let mut config = Config::parse(std::env::args_os().skip(1), |name| std::env::var_os(name))?;
        config.resolve_console_file()?;
        config.resolve_entry_file()?;
        Ok(config)
    }

    /// The testable half of [`Config::from_args`]: an argument list and an environment lookup.
    ///
    /// `env` is a function rather than a snapshot so the caller decides which facts exist; the
    /// process environment is one caller and a `HashMap` in a test is another.
    pub fn parse<I>(args: I, env: impl Fn(&str) -> Option<OsString>) -> Result<Config, ConfigError>
    where
        I: IntoIterator<Item = OsString>,
    {
        let mut install = None;
        let mut data = None;
        let mut port = None;
        let mut token_file = None;
        let mut files_root = None;
        let mut files_shared_root = None;
        let mut release_version = None;
        let mut release_sha = None;
        let mut release_channel = None;
        let mut console_url: Option<String> = None;
        let mut console_token_file: Option<PathBuf> = None;
        let mut mesh_broker: Option<String> = None;
        let mut mesh_brokers: Option<String> = None;
        let mut mesh_relay: Option<String> = None;
        let mut mesh_relays: Option<String> = None;
        let mut mesh_stun: Option<String> = None;
        let mut mesh_broker_pin: Option<String> = None;
        let mut mesh_broker_pin_next: Option<String> = None;
        let mut mesh_broker_allow_insecure = false;
        let mut entry = EntryConfig::default();

        // The launcher's own mark, not an inference from the argv: a hand-started process given the
        // launcher's release flags is still not supervised, and must not exit after an enrollment.
        let supervised = env("SUMMRISE_SUPERVISED")
            .and_then(|value| value.to_str().map(|text| text == "1"))
            .unwrap_or(false);

        let mut arguments = args.into_iter();
        while let Some(argument) = arguments.next() {
            let flag = argument.to_str().and_then(Flag::parse).ok_or_else(|| {
                ConfigError::UnknownArgument(argument.to_string_lossy().into_owned())
            })?;
            let value = match flag {
                // The one switch: bare, so it is answered before a value is read.
                Flag::MeshBrokerAllowInsecure => {
                    mesh_broker_allow_insecure = true;
                    continue;
                }
                _ => arguments
                    .next()
                    .ok_or(ConfigError::MissingValue(flag.name()))?,
            };
            match flag {
                Flag::Install => install = Some(PathBuf::from(value)),
                Flag::Data => data = Some(PathBuf::from(value)),
                Flag::Port => port = Some(parse_port(&value)?),
                Flag::TokenFile => token_file = Some(PathBuf::from(value)),
                Flag::FilesRoot => files_root = Some(PathBuf::from(value)),
                Flag::FilesSharedRoot => files_shared_root = Some(PathBuf::from(value)),
                Flag::ReleaseVersion => release_version = Some(text_value(&value, flag.name())?),
                Flag::ReleaseSha => release_sha = Some(text_value(&value, flag.name())?),
                Flag::ReleaseChannel => release_channel = Some(parse_channel(&value)?),
                Flag::ConsoleUrl => console_url = Some(text_value(&value, flag.name())?),
                Flag::ConsoleToken => console_token_file = Some(PathBuf::from(value)),
                Flag::MeshBroker => mesh_broker = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokers => mesh_brokers = Some(text_value(&value, flag.name())?),
                Flag::MeshRelay => mesh_relay = Some(text_value(&value, flag.name())?),
                Flag::MeshRelays => mesh_relays = Some(text_value(&value, flag.name())?),
                Flag::MeshStun => mesh_stun = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokerPin => mesh_broker_pin = Some(text_value(&value, flag.name())?),
                Flag::MeshBrokerPinNext => {
                    mesh_broker_pin_next = Some(text_value(&value, flag.name())?)
                }
                Flag::EntryBind => {
                    entry.public_bind = Some(parse_socket_addr(&value, ENTRY_BIND_FLAG)?)
                }
                Flag::EntryCert => entry.tls_cert_file = Some(PathBuf::from(value)),
                Flag::EntryKey => entry.tls_key_file = Some(PathBuf::from(value)),
                Flag::EntryHost => entry.allowed_hosts.push(text_value(&value, flag.name())?),
                Flag::EntryTrustedProxy => {
                    entry.trusted_proxy = Some(parse_ip_addr(&value, ENTRY_TRUSTED_PROXY_FLAG)?)
                }
                Flag::EntryPageDir => entry.page_dir = Some(PathBuf::from(value)),
                Flag::EntryControlPlane => {
                    entry.control_plane = Some(text_value(&value, flag.name())?)
                }
                Flag::MeshBrokerAllowInsecure => unreachable!("handled before the value is read"),
            }
        }

        let install = install
            .or_else(|| env("SUMMRISE_INSTALL").map(PathBuf::from))
            .ok_or(ConfigError::Missing {
                option: "--install",
                env: "SUMMRISE_INSTALL",
            })?;
        let data = data
            .or_else(|| env("SUMMRISE_DATA").map(PathBuf::from))
            .ok_or(ConfigError::Missing {
                option: "--data",
                env: "SUMMRISE_DATA",
            })?;
        let port = match port {
            Some(port) => port,
            None => match env("SUMMRISE_PORT") {
                Some(value) => parse_port(&value)?,
                None => DEFAULT_PORT,
            },
        };
        let token_file = token_file
            .or_else(|| env("SUMMRISE_TOKEN_FILE").map(PathBuf::from))
            .unwrap_or_else(|| data.join("token"));
        // The default is inside the data directory: one directory the uninstaller and the backup
        // already know about. An operator can move the sandbox with --files-root, never widen it.
        let files_root = files_root
            .or_else(|| env("SUMMRISE_FILES_ROOT").map(PathBuf::from))
            .unwrap_or_else(|| data.join("workspace"));
        let files_shared_root =
            files_shared_root.or_else(|| env("SUMMRISE_FILES_SHARED_ROOT").map(PathBuf::from));

        let console_url = console_url.or_else(|| {
            env("SUMMRISE_CONSOLE_URL").and_then(|value| value.to_str().map(str::to_owned))
        });
        let console_token_file =
            console_token_file.or_else(|| env("SUMMRISE_CONSOLE_TOKEN_FILE").map(PathBuf::from));
        match (&console_url, &console_token_file) {
            (None, None) => {}
            (Some(_), Some(_)) => {}
            (None, Some(_)) => {
                return Err(ConfigError::Missing {
                    option: CONSOLE_URL_FLAG,
                    env: "SUMMRISE_CONSOLE_URL",
                })
            }
            (Some(_), None) => {
                return Err(ConfigError::Missing {
                    option: CONSOLE_TOKEN_FLAG,
                    env: "SUMMRISE_CONSOLE_TOKEN_FILE",
                })
            }
        }

        let mesh_broker = mesh_broker.or_else(|| {
            env("SUMMRISE_MESH_BROKER").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_brokers = mesh_brokers.or_else(|| {
            env("SUMMRISE_MESH_BROKERS").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_relay = mesh_relay.or_else(|| {
            env("SUMMRISE_MESH_RELAY").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_relays = mesh_relays.or_else(|| {
            env("SUMMRISE_MESH_RELAYS").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_stun = mesh_stun.or_else(|| {
            env("SUMMRISE_MESH_STUN").and_then(|value| value.to_str().map(str::to_owned))
        });
        let mesh_broker = reconcile_endpoints(mesh_broker, mesh_brokers, MESH_BROKERS_FLAG)?;
        let mesh_relay = reconcile_endpoints(mesh_relay, mesh_relays, MESH_RELAYS_FLAG)?;
        if (mesh_relay.is_some() || mesh_stun.is_some()) && mesh_broker.is_none() {
            // A relay is the floor a rendezvous fallback lands on, and a STUN reflector only
            // names the address this device publishes there. Without a broker neither could ever
            // be used: the operator named half of a feature, and serving as if they had named
            // none is the silent failure this refuses.
            return Err(ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            });
        }

        let console_allow_plaintext = console_url.is_some();
        // A Host header is case-insensitive and every browser lowercases it: normalize the
        // allowlist here, whether a value came from `--entry-host` or the file, so a mixed-case
        // flag still matches the header it is compared with.
        entry.allowed_hosts = entry
            .allowed_hosts
            .iter()
            .map(|host| host.trim().to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .collect();
        Ok(Config {
            install,
            data,
            port,
            token_file,
            files_root,
            files_shared_root,
            release_version,
            release_sha,
            release_channel,
            supervised,
            console_allow_plaintext,
            console_url,
            console_token_file,
            mesh_broker,
            mesh_relay,
            mesh_stun,
            mesh_broker_pin,
            mesh_broker_pin_next,
            mesh_broker_allow_insecure,
            entry,
        })
    }

    /// The release facts this process was started with.
    ///
    /// The launcher always passes all three flags; a standalone start passes none and gets the crate
    /// version with an empty digest and the stable channel, because a development process has no
    /// verified release pair to claim and has opted into nothing.
    pub fn release(&self) -> Release {
        let standalone = Release::standalone();
        Release {
            version: self.release_version.clone().unwrap_or(standalone.version),
            sha256: self.release_sha.clone().unwrap_or(standalone.sha256),
            channel: self
                .release_channel
                .unwrap_or(Channel::Stable)
                .as_str()
                .to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::super::*;
    use super::*;

    #[test]
    fn all_nineteen_flags_are_parsed() {
        let pin = "ab".repeat(32);
        let pin_next = "cd".repeat(32);
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--port",
                "18081",
                "--token-file",
                "/etc/summrise/token",
                "--files-root",
                "/srv/summrise/workspace",
                "--files-shared-root",
                "/srv/summrise/shared",
                "--release-version",
                "2.0.3",
                "--release-sha",
                "b1946ac92492d2347c6235b4d2611184",
                "--release-channel",
                "canary",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080",
                MESH_RELAY_FLAG,
                "127.0.0.1:9000",
                MESH_RELAYS_FLAG,
                "127.0.0.1:9000",
                MESH_STUN_FLAG,
                "203.0.113.10:3478",
                MESH_BROKER_PIN_FLAG,
                pin.as_str(),
                MESH_BROKER_PIN_NEXT_FLAG,
                pin_next.as_str(),
                MESH_BROKER_ALLOW_INSECURE_FLAG,
            ],
            &[],
        )
        .expect("a complete command line parses");

        assert_eq!(
            config,
            Config {
                install: PathBuf::from("/opt/summrise"),
                data: PathBuf::from("/var/lib/summrise"),
                port: 18_081,
                token_file: PathBuf::from("/etc/summrise/token"),
                files_root: PathBuf::from("/srv/summrise/workspace"),
                files_shared_root: Some(PathBuf::from("/srv/summrise/shared")),
                release_version: Some("2.0.3".to_owned()),
                release_sha: Some("b1946ac92492d2347c6235b4d2611184".to_owned()),
                release_channel: Some(Channel::Canary),
                supervised: false,
                console_url: None,
                console_token_file: None,
                console_allow_plaintext: false,
                mesh_broker: Some("http://127.0.0.1:8080".to_owned()),
                mesh_relay: Some("127.0.0.1:9000".to_owned()),
                mesh_stun: Some("203.0.113.10:3478".to_owned()),
                mesh_broker_pin: Some(pin),
                mesh_broker_pin_next: Some(pin_next),
                mesh_broker_allow_insecure: true,
                entry: crate::entry::EntryConfig::default(),
            }
        );
        assert_eq!(
            config.release(),
            Release {
                version: "2.0.3".to_owned(),
                sha256: "b1946ac92492d2347c6235b4d2611184".to_owned(),
                channel: "canary".to_owned(),
            }
        );
    }

    #[test]
    fn an_entry_host_is_normalized_to_lowercase() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--entry-host",
                " Entry.Test ",
                "--entry-host",
                "second.test",
            ],
            &[],
        )
        .expect("the entry hosts parse");
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["entry.test".to_owned(), "second.test".to_owned()],
            "a Host header is lowercase, so the allowlist is too"
        );
    }

    #[test]
    fn the_mesh_link_is_off_when_no_flag_names_a_broker() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(
            (config.mesh_broker, config.mesh_relay, config.mesh_stun),
            (None, None, None),
            "absent flags mean the mesh is not started, exactly as before it existed"
        );
    }

    #[test]
    fn the_mesh_facts_come_from_the_environment_too() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[
                ("SUMMRISE_MESH_BROKER", "http://10.0.0.5:8080"),
                ("SUMMRISE_MESH_RELAY", "10.0.0.5:9000"),
                ("SUMMRISE_MESH_STUN", "203.0.113.10:3478"),
            ],
        )
        .expect("the environment supplies both facts");

        assert_eq!(
            (
                config.mesh_broker.as_deref(),
                config.mesh_relay.as_deref(),
                config.mesh_stun.as_deref(),
            ),
            (
                Some("http://10.0.0.5:8080"),
                Some("10.0.0.5:9000"),
                Some("203.0.113.10:3478")
            )
        );
    }

    #[test]
    fn a_mesh_broker_without_a_relay_is_a_direct_only_mesh() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
            ],
            &[],
        )
        .expect("a broker alone is a complete mesh configuration");

        assert_eq!(config.mesh_broker.as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(
            config.mesh_relay, None,
            "no relay means a connect that needs one is a typed failure, not a hang"
        );
    }

    #[test]
    fn a_mesh_relay_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_RELAY_FLAG,
                "127.0.0.1:9000",
            ],
            &[],
        )
        .expect_err("a relay with no rendezvous can never be reached");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the relay usable"
        );
    }

    #[test]
    fn a_mesh_stun_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_STUN_FLAG,
                "203.0.113.10:3478",
            ],
            &[],
        )
        .expect_err("a reflection with nowhere to publish it is a half-fact");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the reflector useful"
        );
    }

    #[test]
    fn the_broker_list_flag_is_a_set() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080,http://10.0.0.5:8080",
            ],
            &[],
        )
        .expect("a broker list is a mesh configuration");

        assert_eq!(
            config.mesh_broker.as_deref(),
            Some("http://127.0.0.1:8080,http://10.0.0.5:8080"),
            "the list is carried whole to the mesh, which is the one owner of its grammar"
        );
    }

    #[test]
    fn the_legacy_and_new_config_members_that_disagree_are_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_BROKER_FLAG,
                "http://127.0.0.1:8080",
                MESH_BROKERS_FLAG,
                "http://127.0.0.1:8080,http://127.0.0.2:8080",
            ],
            &[],
        )
        .expect_err("an old binary would see one broker, a new one two");
        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: MESH_BROKERS_FLAG,
                    ..
                }
            ),
            "the refusal names the list flag: {error:?}"
        );
    }

    #[test]
    fn a_relay_list_without_a_broker_is_refused() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                MESH_RELAYS_FLAG,
                "127.0.0.1:9000,127.0.0.1:9001",
            ],
            &[],
        )
        .expect_err("relays with no rendezvous can never be reached");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: MESH_BROKER_FLAG,
                env: "SUMMRISE_MESH_BROKER",
            },
            "the refusal names the flag that would make the relays usable"
        );
    }

    #[test]
    fn the_release_facts_fall_back_to_the_crate_version_for_a_standalone_start() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(config.release_version, None);
        assert_eq!(config.release_sha, None);
        assert_eq!(config.release_channel, None);
        assert_eq!(
            config.release(),
            Release {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                sha256: String::new(),
                channel: "stable".to_owned(),
            },
            "a development start claims no verified digest and follows stable"
        );
    }

    #[test]
    fn the_launcher_passes_the_release_channel_the_sidecar_names() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--release-channel",
                "canary",
            ],
            &[],
        )
        .expect("the channel flag parses");

        assert_eq!(
            config.release_channel,
            Some(summrise_release::Channel::Canary)
        );
        assert_eq!(
            config.release().channel,
            "canary",
            "the release facts report the channel the launcher booted the sidecar for"
        );
    }

    #[test]
    fn an_unknown_release_channel_is_refused_by_name() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--release-channel",
                "beta",
            ],
            &[],
        )
        .expect_err("an unknown channel is not one this build follows");

        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: "--release-channel",
                    ..
                }
            ),
            "the refusal names the flag: {error}"
        );
    }

    #[test]
    fn the_port_and_token_file_default_from_the_data_directory() {
        let config = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("install and data are enough");

        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.port, 7_737);
        assert_eq!(
            config.token_file,
            PathBuf::from("/var/lib/summrise/token"),
            "the launcher does not pass --token-file, so it must default under <data>"
        );
        assert_eq!(
            config.files_root,
            PathBuf::from("/var/lib/summrise/workspace"),
            "the capability's sandbox roots under <data> unless the operator moves it"
        );
    }

    #[test]
    fn the_files_root_flag_and_environment_are_read() {
        let from_flag = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--files-root",
                "/srv/flag",
            ],
            &[],
        )
        .expect("the flag parses");
        assert_eq!(from_flag.files_root, PathBuf::from("/srv/flag"));

        let from_env = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[("SUMMRISE_FILES_ROOT", "/srv/env")],
        )
        .expect("the environment parses");
        assert_eq!(from_env.files_root, PathBuf::from("/srv/env"));
    }

    #[test]
    fn the_environment_supplies_every_fact() {
        let config = parse(
            &[],
            &[
                ("SUMMRISE_INSTALL", "/opt/summrise"),
                ("SUMMRISE_DATA", "/var/lib/summrise"),
                ("SUMMRISE_PORT", "18082"),
                ("SUMMRISE_TOKEN_FILE", "/etc/summrise/token"),
                ("SUMMRISE_FILES_ROOT", "/srv/summrise/workspace"),
            ],
        )
        .expect("the environment can configure every field");

        assert_eq!(
            config,
            Config {
                install: PathBuf::from("/opt/summrise"),
                data: PathBuf::from("/var/lib/summrise"),
                port: 18_082,
                token_file: PathBuf::from("/etc/summrise/token"),
                files_root: PathBuf::from("/srv/summrise/workspace"),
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
        );
    }

    #[test]
    fn a_flag_wins_over_the_environment() {
        let config = parse(
            &[
                "--install",
                "/flag/install",
                "--port",
                "19000",
                "--files-root",
                "/flag/files",
            ],
            &[
                ("SUMMRISE_INSTALL", "/env/install"),
                ("SUMMRISE_DATA", "/env/data"),
                ("SUMMRISE_PORT", "18082"),
                ("SUMMRISE_FILES_ROOT", "/env/files"),
            ],
        )
        .expect("the command line parses");

        assert_eq!(config.install, PathBuf::from("/flag/install"));
        assert_eq!(config.data, PathBuf::from("/env/data"));
        assert_eq!(config.port, 19_000);
        assert_eq!(config.files_root, PathBuf::from("/flag/files"));
    }

    #[test]
    fn the_launcher_marks_its_child_as_supervised() {
        let args = [
            "--install",
            "/opt/summrise",
            "--data",
            "/var/lib/summrise",
            "--port",
            "18081",
            "--token-file",
            "/etc/summrise/token",
            "--files-root",
            "/srv/summrise/workspace",
        ];
        let plain = parse(&args, &[]).expect("the command line parses");
        assert!(
            !plain.supervised,
            "a hand-started process is not supervised"
        );

        let marked =
            parse(&args, &[("SUMMRISE_SUPERVISED", "1")]).expect("the launcher's mark parses");
        assert!(
            marked.supervised,
            "the launcher's child knows it is supervised"
        );

        let other = parse(&args, &[("SUMMRISE_SUPERVISED", "0")]).expect("any other value parses");
        assert!(!other.supervised, "only 1 is the mark");
    }

    #[test]
    fn the_console_link_is_off_unless_both_flags_are_given() {
        let off = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[],
        )
        .expect("the console is optional");
        assert_eq!(off.console_url, None);
        assert_eq!(off.console_token_file, None);

        let on = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--console-url",
                "https://console.example.test",
                "--console-token-file",
                "/etc/summrise/console.json",
            ],
            &[],
        )
        .expect("both console facts parse");
        assert_eq!(
            on.console_url.as_deref(),
            Some("https://console.example.test")
        );
        assert_eq!(
            on.console_token_file,
            Some(PathBuf::from("/etc/summrise/console.json"))
        );

        let url_only = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--console-url",
                "https://console.example.test",
            ],
            &[],
        )
        .expect_err("a URL without a token would connect and be refused");
        assert_eq!(
            url_only,
            ConfigError::Missing {
                option: "--console-token-file",
                env: "SUMMRISE_CONSOLE_TOKEN_FILE",
            }
        );
    }

    #[test]
    fn a_missing_install_is_a_typed_error_not_a_panic() {
        let error = parse(&["--data", "/var/lib/summrise"], &[]).expect_err("install is required");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: "--install",
                env: "SUMMRISE_INSTALL",
            }
        );
    }

    #[test]
    fn a_missing_data_directory_is_a_typed_error_not_a_panic() {
        let error = parse(&["--install", "/opt/summrise"], &[]).expect_err("data is required");

        assert_eq!(
            error,
            ConfigError::Missing {
                option: "--data",
                env: "SUMMRISE_DATA",
            }
        );
    }

    #[test]
    fn an_invalid_port_is_a_typed_error() {
        for value in ["not-a-port", "70000", "-1", ""] {
            let error = parse(
                &[
                    "--install",
                    "/opt/summrise",
                    "--data",
                    "/var/lib/summrise",
                    "--port",
                    value,
                ],
                &[],
            )
            .expect_err("that is not a port");

            assert!(
                matches!(
                    error,
                    ConfigError::Invalid {
                        option: "--port",
                        ..
                    }
                ),
                "'{value}' must name the port flag: {error:?}"
            );
        }

        let error = parse(
            &["--install", "/opt/summrise", "--data", "/var/lib/summrise"],
            &[("SUMMRISE_PORT", "eighty")],
        )
        .expect_err("the environment port is read with the same rule");

        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    option: "--port",
                    ..
                }
            ),
            "an environment port fails the same way: {error:?}"
        );
    }

    #[test]
    fn an_unknown_argument_is_refused_by_name() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--verbose",
            ],
            &[],
        )
        .expect_err("--verbose is not a flag");

        assert_eq!(error, ConfigError::UnknownArgument("--verbose".to_owned()));
    }

    #[test]
    fn a_flag_without_a_value_is_refused_by_name() {
        let error = parse(&["--install"], &[]).expect_err("--install needs a value");

        assert_eq!(error, ConfigError::MissingValue("--install"));
    }

    /// The entry door's flags parse into the entry facts, one flag per fact.
    #[test]
    fn the_entry_flags_parse_into_the_entry_config() {
        let config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                ENTRY_BIND_FLAG,
                "127.0.0.1:7738",
                ENTRY_CERT_FLAG,
                "/etc/summrise/leaf.pem",
                ENTRY_KEY_FLAG,
                "/etc/summrise/leaf-key.pem",
                ENTRY_HOST_FLAG,
                "9vh.summrise.internal",
                ENTRY_HOST_FLAG,
                "summrise.internal",
                ENTRY_TRUSTED_PROXY_FLAG,
                "100.85.163.159",
                ENTRY_PAGE_DIR_FLAG,
                "/srv/page",
            ],
            &[],
        )
        .expect("the flags parse");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:7738".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.tls_cert_file,
            Some(PathBuf::from("/etc/summrise/leaf.pem"))
        );
        assert_eq!(
            config.entry.tls_key_file,
            Some(PathBuf::from("/etc/summrise/leaf-key.pem"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec![
                "9vh.summrise.internal".to_owned(),
                "summrise.internal".to_owned()
            ]
        );
        assert_eq!(
            config.entry.trusted_proxy,
            Some("100.85.163.159".parse().expect("an address"))
        );
        assert_eq!(config.entry.page_dir, Some(PathBuf::from("/srv/page")));
    }

    /// A bad entry address is refused by name, like every other typed flag value.
    #[test]
    fn an_invalid_entry_bind_is_a_typed_error() {
        let error = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                ENTRY_BIND_FLAG,
                "not-an-address",
            ],
            &[],
        )
        .expect_err("not an address");
        assert!(
            matches!(&error, ConfigError::Invalid { option, .. } if *option == ENTRY_BIND_FLAG),
            "{error:?}"
        );
    }
}
