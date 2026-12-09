//! `summrise-broker` — the phase-2 rendezvous, as a process.
//!
//! It serves the local rendezvous on plain HTTP by default: `POST /register`,
//! `GET /lookup/:peer_id`, `POST /request/:target` and `GET /requests/:target`.
//! The request routes carry a signed note naming a requester, a target and a
//! relay session, and no payload. It prints the address it bound on **stdout,
//! as one line, and nothing else**, so a script can start it on port 0 and
//! learn the port without guessing.
//!
//! Flags:
//!
//! - `--bind <address>` — the listener. The default is `127.0.0.1:0`: loopback
//!   and an ephemeral port.
//! - `--allow-public-bind` — opt in to a plaintext bind outside the local
//!   boundary (loopback, RFC 1918 private, link-local, IPv6 unique-local, or
//!   the `100.64.0.0/10` tailnet). The plaintext broker is only safe there
//!   behind a TLS terminator; without this flag such an address is refused
//!   with exit code 2, before the socket is bound.
//! - `--tls-identity <path>` — serve HTTPS (TLS 1.3) with this persisted
//!   Ed25519 identity instead of plaintext HTTP. A bind outside the local
//!   boundary is allowed then, because the control plane is no longer
//!   plaintext.
//! - `--init-identity <path>` — mint a fresh identity there (never
//!   overwriting), print its pin and exit.
//! - `--print-pin` — print the pin of `--tls-identity` and exit, binding
//!   nothing.
//! - `--help` — the usage line.
//!
//! The pin is the broker's Ed25519 public key as 64 hex characters. Clients
//! pin it; there is no CA, no hostname check and no expiry.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;

use summrise_mesh::broker::Broker;
use summrise_mesh::broker_tls::{self, IdentityFileError};
use summrise_mesh::is_local_address;

const USAGE: &str = "usage: summrise-broker [--bind <address>] [--allow-public-bind] \
                     [--tls-identity <path>] [--init-identity <path>] [--print-pin]";
const DEFAULT_BIND: &str = "127.0.0.1:0";

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Arguments {
    /// Serve on this address, over TLS when an identity is named.
    Serve {
        /// The listener address.
        bind: String,
        /// Whether a plaintext bind outside the local boundary was explicitly
        /// allowed.
        allow_public_bind: bool,
        /// The identity file that turns the listener into HTTPS.
        tls_identity: Option<String>,
    },
    /// Mint an identity, print its pin and exit.
    InitIdentity {
        /// Where the new identity is written.
        path: String,
    },
    /// Print an existing identity's pin and exit.
    PrintPin {
        /// The identity file to read.
        tls_identity: String,
    },
    /// Print the usage and exit successfully.
    Help,
}

fn parse_arguments(mut args: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut bind = DEFAULT_BIND.to_owned();
    let mut allow_public_bind = false;
    let mut tls_identity = None;
    let mut init_identity = None;
    let mut print_pin = false;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--bind" => {
                bind = args
                    .next()
                    .ok_or_else(|| format!("--bind needs an address; {USAGE}"))?;
            }
            "--allow-public-bind" => allow_public_bind = true,
            "--tls-identity" => {
                tls_identity = Some(
                    args.next()
                        .ok_or_else(|| format!("--tls-identity needs a path; {USAGE}"))?,
                );
            }
            "--init-identity" => {
                init_identity = Some(
                    args.next()
                        .ok_or_else(|| format!("--init-identity needs a path; {USAGE}"))?,
                );
            }
            "--print-pin" => print_pin = true,
            "--help" | "-h" => return Ok(Arguments::Help),
            other => return Err(format!("unknown argument {other:?}; {USAGE}")),
        }
    }
    // One invocation does one one-shot job: a key is minted or a pin is read.
    if init_identity.is_some() && print_pin {
        return Err(format!(
            "--init-identity and --print-pin are exclusive modes; {USAGE}"
        ));
    }
    if print_pin {
        let tls_identity =
            tls_identity.ok_or_else(|| format!("--print-pin needs --tls-identity; {USAGE}"))?;
        return Ok(Arguments::PrintPin { tls_identity });
    }
    if let Some(path) = init_identity {
        return Ok(Arguments::InitIdentity { path });
    }
    Ok(Arguments::Serve {
        bind,
        allow_public_bind,
        tls_identity,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    let arguments = match parse_arguments(std::env::args().skip(1)) {
        Ok(arguments) => arguments,
        Err(message) => {
            eprintln!("summrise-broker: {message}");
            return ExitCode::from(2);
        }
    };
    match arguments {
        Arguments::Help => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Arguments::InitIdentity { path } => match broker_tls::mint_identity(Path::new(&path)) {
            Ok(identity) => {
                println!("pin {}", broker_tls::pin(&identity));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("summrise-broker: --init-identity {path}: {error}");
                ExitCode::from(2)
            }
        },
        Arguments::PrintPin { tls_identity } => {
            match broker_tls::load_identity(Path::new(&tls_identity)) {
                Ok(identity) => {
                    println!("pin {}", broker_tls::pin(&identity));
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    report_identity_error("--tls-identity", &tls_identity, &error);
                    ExitCode::from(2)
                }
            }
        }
        Arguments::Serve {
            bind,
            allow_public_bind,
            tls_identity,
        } => serve(bind, allow_public_bind, tls_identity).await,
    }
}

/// The broker's one error line for an identity that could not be used.
fn report_identity_error(flag: &str, path: &str, error: &IdentityFileError) {
    match error {
        IdentityFileError::Missing(_) => {
            eprintln!("summrise-broker: {flag} {path} does not exist");
        }
        other => eprintln!("summrise-broker: {other}"),
    }
}

/// Bind and serve, plaintext unless an identity was named.
async fn serve(bind: String, allow_public_bind: bool, tls_identity: Option<String>) -> ExitCode {
    let address: SocketAddr = match bind.parse() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("summrise-broker: --bind {bind} is not a socket address: {error}");
            return ExitCode::from(2);
        }
    };
    let identity = match tls_identity.as_deref() {
        Some(path) => match broker_tls::load_identity(Path::new(path)) {
            Ok(identity) => Some(identity),
            Err(error) => {
                report_identity_error("--tls-identity", path, &error);
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    if !is_local_address(address.ip()) && identity.is_none() {
        if !allow_public_bind {
            eprintln!(
                "summrise-broker: refusing to bind {address}: the broker serves plaintext HTTP; \
                 bind loopback or a private/tailnet address, or put TLS in front; \
                 --allow-public-bind only behind a TLS terminator (phase 2b)"
            );
            return ExitCode::from(2);
        }
        eprintln!(
            "summrise-broker: warning: --allow-public-bind is set, so the plaintext HTTP broker is \
             binding {address} where anyone who can reach it can read and forge rendezvous metadata; \
             put a TLS terminator in front (phase 2b)"
        );
    }

    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("summrise-broker: cannot bind {address}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let address = match listener.local_addr() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("summrise-broker: cannot read the bound address: {error}");
            return ExitCode::FAILURE;
        }
    };
    // THE CONTRACT: one line, the bound address, before the first request is
    // served. A caller that reads this line has no need to guess a port.
    println!("{address}");

    match identity {
        Some(identity) => {
            // TLS facts go to stderr; stdout stays the one address line.
            let pin = broker_tls::pin(&identity);
            if is_local_address(address.ip()) {
                eprintln!("summrise-broker: TLS on; broker pin {pin}");
            } else {
                eprintln!("summrise-broker: TLS on; broker pin {pin}; binding {address}");
            }
            if let Err(error) = Broker::new().serve_tls(listener, identity).await {
                eprintln!("summrise-broker: the listener failed: {error}");
                return ExitCode::FAILURE;
            }
        }
        None => {
            if let Err(error) = Broker::new().serve(listener).await {
                eprintln!("summrise-broker: the listener failed: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Arguments, String> {
        parse_arguments(args.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn the_default_bind_is_loopback_and_ephemeral() {
        assert_eq!(
            parse(&[]),
            Ok(Arguments::Serve {
                bind: DEFAULT_BIND.to_owned(),
                allow_public_bind: false,
                tls_identity: None,
            })
        );
    }

    #[test]
    fn bind_comes_from_the_flag() {
        assert_eq!(
            parse(&["--bind", "0.0.0.0:9090"]),
            Ok(Arguments::Serve {
                bind: "0.0.0.0:9090".to_owned(),
                allow_public_bind: false,
                tls_identity: None,
            })
        );
    }

    #[test]
    fn the_public_bind_override_comes_from_the_flag() {
        assert_eq!(
            parse(&["--allow-public-bind"]),
            Ok(Arguments::Serve {
                bind: DEFAULT_BIND.to_owned(),
                allow_public_bind: true,
                tls_identity: None,
            })
        );
    }

    #[test]
    fn a_tls_identity_parses_into_the_serve_mode() {
        assert_eq!(
            parse(&["--tls-identity", "broker.key"]),
            Ok(Arguments::Serve {
                bind: DEFAULT_BIND.to_owned(),
                allow_public_bind: false,
                tls_identity: Some("broker.key".to_owned()),
            })
        );
    }

    #[test]
    fn print_pin_without_a_tls_identity_is_a_usage_error() {
        let error = parse(&["--print-pin"]).expect_err("--print-pin needs --tls-identity");
        assert!(
            error.contains("--print-pin") && error.contains("--tls-identity"),
            "the error names both flags: {error}"
        );
    }

    #[test]
    fn init_identity_and_print_pin_are_exclusive_modes() {
        assert!(
            parse(&[
                "--init-identity",
                "new.key",
                "--print-pin",
                "--tls-identity",
                "old.key"
            ])
            .is_err(),
            "one invocation does one one-shot job"
        );
    }

    #[test]
    fn print_pin_with_a_tls_identity_is_a_one_shot_mode() {
        assert_eq!(
            parse(&["--print-pin", "--tls-identity", "broker.key"]),
            Ok(Arguments::PrintPin {
                tls_identity: "broker.key".to_owned(),
            })
        );
    }

    #[test]
    fn init_identity_is_a_one_shot_mode() {
        assert_eq!(
            parse(&["--init-identity", "new.key"]),
            Ok(Arguments::InitIdentity {
                path: "new.key".to_owned(),
            })
        );
    }

    #[test]
    fn a_bind_without_a_value_is_refused() {
        assert!(parse(&["--bind"]).is_err());
    }

    #[test]
    fn an_unknown_argument_is_refused() {
        let error = parse(&["--port", "1"]).expect_err("an unknown flag is not a bind");
        assert!(
            error.contains("--port"),
            "the error names the argument: {error}"
        );
    }

    #[test]
    fn help_prints_usage_and_stops() {
        assert_eq!(parse(&["--help"]), Ok(Arguments::Help));
        assert_eq!(parse(&["-h"]), Ok(Arguments::Help));
    }
}
