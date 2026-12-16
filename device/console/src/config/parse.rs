//! Parsing the process command line into a [`Config`].

use std::net::IpAddr;
use std::path::PathBuf;

use super::{
    default_version, parse_switch, Config, ConfigError, Flag, SubkeyConfig, BIND_FLAG, DATA_FLAG,
    DEFAULT_BIND, DEFAULT_PORT, ENTRY_LISTENER_FLAG, GRANT_KEY_FLAG, MESH_BROKER_FLAG,
    MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, PORT_FLAG,
    SUBKEY_CERTIFICATE_FLAG, SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG,
};

impl Config {
    /// Build the configuration from the process command line.
    pub fn from_args() -> Result<Config, ConfigError> {
        Config::parse(std::env::args_os().skip(1))
    }

    /// The testable half of [`Config::from_args`]: an argument list.
    pub fn parse<I>(args: I) -> Result<Config, ConfigError>
    where
        I: IntoIterator<Item = std::ffi::OsString>,
    {
        let mut operator_token_file = None;
        let mut grant_key_file = None;
        let mut subkey_key_file = None;
        let mut subkey_certificate_file = None;
        let mut subkey_min_epoch = None;
        let mut data = None;
        let mut bind = None;
        let mut port = None;
        let mut version = None;
        let mut mesh_broker = None;
        let mut mesh_broker_pin = None;
        let mut mesh_broker_pin_next = None;
        let mut mesh_broker_allow_insecure = false;
        let mut entry_listener = None;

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
                Flag::OperatorToken => operator_token_file = Some(PathBuf::from(value)),
                Flag::GrantKey => grant_key_file = Some(PathBuf::from(value)),
                Flag::SubkeyKey => subkey_key_file = Some(PathBuf::from(value)),
                Flag::SubkeyCertificate => subkey_certificate_file = Some(PathBuf::from(value)),
                Flag::SubkeyMinEpoch => {
                    let text = value.to_string_lossy();
                    subkey_min_epoch =
                        Some(text.parse::<u64>().map_err(|_| ConfigError::Invalid {
                            option: SUBKEY_MIN_EPOCH_FLAG,
                            value: text.into_owned(),
                            expected: "a non-negative integer epoch",
                        })?);
                }
                Flag::Data => data = Some(PathBuf::from(value)),
                Flag::Bind => {
                    let text = value.to_string_lossy();
                    bind = Some(text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
                        option: BIND_FLAG,
                        value: text.into_owned(),
                        expected: "an IP address (127.0.0.1, 0.0.0.0, ::1, ...)",
                    })?);
                }
                Flag::Version => version = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBroker => mesh_broker = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPin => mesh_broker_pin = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPinNext => {
                    mesh_broker_pin_next = Some(value.to_string_lossy().into_owned())
                }
                Flag::MeshBrokerAllowInsecure => unreachable!("handled before the value is read"),
                Flag::EntryListener => {
                    entry_listener = Some(parse_switch(ENTRY_LISTENER_FLAG, &value)?)
                }
                Flag::Port => {
                    let text = value.to_string_lossy();
                    port = Some(text.parse::<u16>().map_err(|_| ConfigError::Invalid {
                        option: PORT_FLAG,
                        value: text.into_owned(),
                        expected: "a TCP port (0..=65535)",
                    })?);
                }
            }
        }

        let mesh_broker_trust = summrise_mesh::BrokerTrust::from_hex(
            mesh_broker_pin.as_deref(),
            mesh_broker_pin_next.as_deref(),
            mesh_broker_allow_insecure,
        )
        .map_err(|_| ConfigError::Invalid {
            option: if mesh_broker_pin.is_none() {
                MESH_BROKER_PIN_NEXT_FLAG
            } else {
                MESH_BROKER_PIN_FLAG
            },
            value: mesh_broker_pin
                .clone()
                .or_else(|| mesh_broker_pin_next.clone())
                .unwrap_or_default(),
            expected: "64 hex characters naming an Ed25519 public key; at most two distinct pins; a next pin needs a primary",
        })?;

        // The subkey files are one deployment fact: both or neither, and the floor only with
        // them. A half pair is a named error, never a silently ignored flag.
        let subkey = match (subkey_key_file, subkey_certificate_file) {
            (None, None) => {
                if let Some(epoch) = subkey_min_epoch {
                    return Err(ConfigError::Invalid {
                        option: SUBKEY_MIN_EPOCH_FLAG,
                        value: epoch.to_string(),
                        expected:
                            "a floor only with --subkey-key-file and --subkey-certificate-file",
                    });
                }
                None
            }
            (Some(key_file), Some(certificate_file)) => Some(SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch: subkey_min_epoch.unwrap_or(0),
            }),
            (Some(_), None) => return Err(ConfigError::Missing(SUBKEY_CERTIFICATE_FLAG)),
            (None, Some(_)) => return Err(ConfigError::Missing(SUBKEY_KEY_FLAG)),
        };
        Ok(Config {
            operator_token_file: operator_token_file
                .ok_or(ConfigError::Missing(OPERATOR_TOKEN_FLAG))?,
            grant_key_file: grant_key_file.ok_or(ConfigError::Missing(GRANT_KEY_FLAG))?,
            subkey,
            data: data.ok_or(ConfigError::Missing(DATA_FLAG))?,
            bind: bind.unwrap_or(DEFAULT_BIND),
            port: port.unwrap_or(DEFAULT_PORT),
            version: version.unwrap_or_else(default_version),
            entry_listener: entry_listener.unwrap_or(false),
            mesh_broker: match mesh_broker {
                Some(value) => {
                    match summrise_mesh::BrokerEndpoint::parse_trusted(&value, &mesh_broker_trust) {
                        // Store the origin the lookup will use: validated once, at startup, so a request
                        // never interprets the operator's spelling again. The pin is carried by the
                        // endpoint type; using it on the wire is C2-2.
                        Ok(endpoint) => {
                            Some(endpoint.origin.to_string().trim_end_matches('/').to_owned())
                        }
                        Err(_) => {
                            return Err(ConfigError::Invalid {
                                option: MESH_BROKER_FLAG,
                                value,
                                expected:
                                    "an http(s) origin such as http://127.0.0.1:8080, with a \
                                       pin on https (a #pin= fragment or the pin flags) and a \
                                       loopback/private plaintext host",
                            });
                        }
                    }
                }
                None => {
                    if !mesh_broker_trust.pins().is_empty() || mesh_broker_allow_insecure {
                        return Err(ConfigError::Missing(MESH_BROKER_FLAG));
                    }
                    None
                }
            },
            mesh_broker_trust,
        })
    }
}
