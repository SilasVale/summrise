//! Parsing the process command line into a [`Config`].

use std::net::IpAddr;
use std::path::PathBuf;

use super::{
    default_version, panel_device, parse_switch, validate_frame_upstream, AccessConfig, Config,
    ConfigError, Flag, OpsPolicy, SubkeyConfig, ACCESS_JWKS_FLAG, BIND_FLAG, DATA_FLAG,
    DEFAULT_BIND, DEFAULT_PORT, ENTRY_LISTENER_FLAG, GRANT_KEY_FLAG, MESH_BROKER_FLAG,
    MESH_BROKER_PIN_FLAG, MESH_BROKER_PIN_NEXT_FLAG, OPERATOR_TOKEN_FLAG, OPS_FRAME_DEVICE_FLAG,
    OPS_FRAME_UPSTREAM_FLAG, OPS_TAKEOVER_FLAG, OPS_VIEW_FLAG, PORT_FLAG, SUBKEY_CERTIFICATE_FLAG,
    SUBKEY_KEY_FLAG, SUBKEY_MIN_EPOCH_FLAG, TRUSTED_PROXY_FLAG,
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
        let mut access_jwks = None;
        let mut access_aud = None;
        let mut access_iss = None;
        let mut mesh_broker = None;
        let mut mesh_broker_pin = None;
        let mut mesh_broker_pin_next = None;
        let mut mesh_broker_allow_insecure = false;
        let mut trusted_proxy = None;
        let mut ops_view = None;
        let mut ops_takeover = None;
        let mut ops_frame_upstream = None;
        let mut ops_device_token_file = None;
        let mut ops_frame_device = None;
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
                Flag::AccessJwks => access_jwks = Some(PathBuf::from(value)),
                Flag::AccessAud => access_aud = Some(value.to_string_lossy().into_owned()),
                Flag::AccessIssuer => access_iss = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBroker => mesh_broker = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPin => mesh_broker_pin = Some(value.to_string_lossy().into_owned()),
                Flag::MeshBrokerPinNext => {
                    mesh_broker_pin_next = Some(value.to_string_lossy().into_owned())
                }
                Flag::MeshBrokerAllowInsecure => unreachable!("handled before the value is read"),
                Flag::OpsView => ops_view = Some(parse_switch(OPS_VIEW_FLAG, &value)?),
                Flag::OpsTakeover => ops_takeover = Some(parse_switch(OPS_TAKEOVER_FLAG, &value)?),
                Flag::EntryListener => {
                    entry_listener = Some(parse_switch(ENTRY_LISTENER_FLAG, &value)?)
                }
                Flag::OpsFrameUpstream => {
                    let text = value.to_string_lossy().into_owned();
                    ops_frame_upstream =
                        Some(validate_frame_upstream(&text).map_err(|_| ConfigError::Invalid {
                            option: OPS_FRAME_UPSTREAM_FLAG,
                            value: text,
                            expected: "a ws:// or wss:// URL with a host, such as ws://127.0.0.1:7738/ops/frames",
                        })?);
                }
                Flag::OpsDeviceToken => ops_device_token_file = Some(PathBuf::from(value)),
                Flag::OpsFrameDevice => {
                    let text = value.to_string_lossy().into_owned();
                    panel_device(&text).map_err(|error| ConfigError::Invalid {
                        option: OPS_FRAME_DEVICE_FLAG,
                        value: text.clone(),
                        expected: error.expected(),
                    })?;
                    ops_frame_device = Some(text);
                }
                Flag::TrustedProxy => {
                    let text = value.to_string_lossy();
                    let address = text.parse::<IpAddr>().map_err(|_| ConfigError::Invalid {
                        option: TRUSTED_PROXY_FLAG,
                        value: text.clone().into_owned(),
                        expected: "the proxy's IP address (for example 100.85.163.159)",
                    })?;
                    // A wildcard would mean "believe any peer that can connect", which is the token
                    // bypass this flag exists to avoid. Name the proxy, not the network it lives on.
                    if address.is_unspecified() {
                        return Err(ConfigError::Invalid {
                            option: TRUSTED_PROXY_FLAG,
                            value: text.into_owned(),
                            expected: "one proxy address, not a wildcard",
                        });
                    }
                    trusted_proxy = Some(address);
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

        // A half-configured frame relay is a startup error, not a runtime surprise: an upstream
        // without its credential can never attach, and a credential without an upstream is a
        // secret the operator thinks is in use when it is not. Two credentials at once would make
        // which one is on the wire an accident, so one path is always chosen explicitly.
        if ops_device_token_file.is_some() && ops_frame_device.is_some() {
            return Err(ConfigError::Invalid {
                option: OPS_FRAME_DEVICE_FLAG,
                value: ops_frame_device.clone().unwrap_or_default(),
                expected: "one credential: --ops-frame-device or --ops-device-token-file, not both",
            });
        }
        match (&ops_frame_upstream, &ops_device_token_file, &ops_frame_device) {
            (None, None, None) => {}
            (None, _, _) => return Err(ConfigError::Missing(OPS_FRAME_UPSTREAM_FLAG)),
            (Some(_), None, None) => {
                return Err(ConfigError::Invalid {
                    option: OPS_FRAME_UPSTREAM_FLAG,
                    value: ops_frame_upstream.clone().unwrap_or_default(),
                    expected: "a frame credential: --ops-frame-device <device id> or --ops-device-token-file <file>",
                })
            }
            _ => {}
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
            trusted_proxy,
            ops_policy: OpsPolicy {
                view: ops_view.unwrap_or(true),
                takeover: ops_takeover.unwrap_or(false),
            },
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
            ops_frame_upstream,
            ops_device_token_file,
            ops_frame_device,
            access: match (access_jwks, access_aud, access_iss) {
                (None, None, None) => None,
                (Some(jwks), Some(audience), Some(issuer)) => Some(AccessConfig {
                    jwks,
                    audience,
                    issuer,
                }),
                _ => {
                    return Err(ConfigError::Missing(ACCESS_JWKS_FLAG));
                }
            },
        })
    }
}
