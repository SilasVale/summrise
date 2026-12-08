//! `summrise-broker` — the phase-2 rendezvous, as a process.
//!
//! It serves the local rendezvous on plain HTTP: `POST /register`,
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
//! - `--allow-public-bind` — opt in to a bind outside the local boundary
//!   (loopback, RFC 1918 private, link-local, IPv6 unique-local, or the
//!   `100.64.0.0/10` tailnet). The broker speaks plaintext HTTP, so a public
//!   bind is only safe behind a TLS terminator (phase 2b); without this flag
//!   such an address is refused with exit code 2, before the socket is bound.
//! - `--help` — the usage line.
//!
//! There is no TLS here. The VPS relay/broker and its certificate are phase 2b.

#![forbid(unsafe_code)]

use std::net::{IpAddr, SocketAddr};
use std::process::ExitCode;

use summrise_mesh::broker::Broker;

const USAGE: &str = "usage: summrise-broker [--bind <address>] [--allow-public-bind]";
const DEFAULT_BIND: &str = "127.0.0.1:0";

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Arguments {
    /// Serve on this address.
    Serve {
        /// The listener address.
        bind: String,
        /// Whether a bind outside the local boundary was explicitly allowed.
        allow_public_bind: bool,
    },
    /// Print the usage and exit successfully.
    Help,
}

fn parse_arguments(mut args: impl Iterator<Item = String>) -> Result<Arguments, String> {
    let mut bind = DEFAULT_BIND.to_owned();
    let mut allow_public_bind = false;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--bind" => {
                bind = args
                    .next()
                    .ok_or_else(|| format!("--bind needs an address; {USAGE}"))?;
            }
            "--allow-public-bind" => allow_public_bind = true,
            "--help" | "-h" => return Ok(Arguments::Help),
            other => return Err(format!("unknown argument {other:?}; {USAGE}")),
        }
    }
    Ok(Arguments::Serve {
        bind,
        allow_public_bind,
    })
}

/// Whether a listener on this address stays inside the broker's plaintext
/// boundary.
///
/// The broker speaks plaintext HTTP and `/lookup` is unauthenticated, so a
/// bind is allowed only where the transport is already local or encrypted:
/// loopback, RFC 1918 private, link-local, IPv6 unique-local (`fc00::/7`) and
/// the IPv4 shared range (`100.64.0.0/10`, the tailnet). Everything else -
/// the wildcard, multicast, documentation ranges and the public internet -
/// needs `--allow-public-bind`, and a public bind needs a TLS terminator in
/// front of it (phase 2b).
fn bind_is_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => {
            address.is_loopback()
                || address.is_private()
                || address.is_link_local()
                // 100.64.0.0/10: the shared address space a tailnet uses.
                || (address.octets()[0] == 100 && (64..=127).contains(&address.octets()[1]))
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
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
    let (bind, allow_public_bind) = match arguments {
        Arguments::Help => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Arguments::Serve {
            bind,
            allow_public_bind,
        } => (bind, allow_public_bind),
    };
    let address: SocketAddr = match bind.parse() {
        Ok(address) => address,
        Err(error) => {
            eprintln!("summrise-broker: --bind {bind} is not a socket address: {error}");
            return ExitCode::from(2);
        }
    };
    if !bind_is_allowed(address.ip()) {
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

    if let Err(error) = Broker::new().serve(listener).await {
        eprintln!("summrise-broker: the listener failed: {error}");
        return ExitCode::FAILURE;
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

    fn allowed(ip: &str) -> bool {
        bind_is_allowed(ip.parse().expect("a test address parses"))
    }

    #[test]
    fn loopback_private_link_local_unique_local_and_tailnet_binds_are_allowed() {
        for ip in [
            "127.0.0.1",
            "::1",
            "10.1.2.3",
            "192.168.1.5",
            "172.16.0.1",
            "100.100.1.2",
            "fd7a:115c:a1e0::1",
            "fe80::1",
        ] {
            assert!(allowed(ip), "{ip} is inside the local boundary");
        }
    }

    #[test]
    fn wildcard_documentation_and_public_binds_are_refused() {
        for ip in ["0.0.0.0", "::", "8.8.8.8", "2001:db8::1"] {
            assert!(!allowed(ip), "{ip} is outside the local boundary");
        }
    }
}
