//! B1: the per-device, owner-only allowlist for non-loopback binds and far targets.
//!
//! Absent, unreadable or malformed is an EMPTY allowlist — fail closed. Loopback is always allowed;
//! privileged ports stay refused by the caller's existing rule validation. Literal IPs only: a
//! wildcard, CIDR, scheme, userinfo, path or port range cannot smuggle a wider audience into a
//! rule than the operator wrote down. No field reaches `state.json` and no MCP tool exposes it.

use std::net::IpAddr;
use std::path::Path;

use serde::Deserialize;

use super::forward_events::ReasonKind;

pub(crate) const ALLOWLIST_FILE: &str = "forward-allowlist.json";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default)]
    bind_hosts: Vec<String>,
    #[serde(default)]
    target_hosts: Vec<String>,
}

/// The parsed allowlist. Only `version: 1` is understood; any other version is empty (fail closed)
/// rather than a guess about a future schema.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Allowlist {
    binds: Vec<IpAddr>,
    targets: Vec<IpAddr>,
}

impl Allowlist {
    /// Read `<data>/forward-allowlist.json`. Every failure is an empty allowlist: a damaged file
    /// must never widen what a rule may reach.
    pub(crate) fn load(data: &Path) -> Self {
        let text = match std::fs::read_to_string(data.join(ALLOWLIST_FILE)) {
            Ok(text) => text,
            Err(_) => return Self::default(),
        };
        let Ok(file) = serde_json::from_str::<File>(&text) else {
            return Self::default();
        };
        if file.version != 1 {
            return Self::default();
        }
        let parse = |hosts: Vec<String>| -> Vec<IpAddr> {
            hosts
                .into_iter()
                .filter_map(|host| host.parse::<IpAddr>().ok())
                .collect()
        };
        Self {
            binds: parse(file.bind_hosts),
            targets: parse(file.target_hosts),
        }
    }

    /// Loopback is always allowed: the device binding its own `127.0.0.1:port` is the normal case.
    fn is_loopback(host: &IpAddr) -> bool {
        match host {
            IpAddr::V4(address) => address.is_loopback(),
            IpAddr::V6(address) => address.is_loopback(),
        }
    }

    fn permits(host: &str, allowed: &[IpAddr]) -> bool {
        let Ok(address) = host.parse::<IpAddr>() else {
            return false; // a name, wildcard, CIDR or bracketed-with-userinfo string is refused
        };
        Self::is_loopback(&address) || allowed.contains(&address)
    }

    /// The typed verdict for a bind endpoint: an unlisted non-loopback host is an OBSERVED policy
    /// refusal, never `unspecified`.
    pub(crate) fn permits_bind(&self, host: &str) -> bool {
        Self::permits(host, &self.binds)
    }

    /// The typed verdict for a far target. `health.target` is checked with the SAME allowlist as
    /// `rule.target`, so a divergent target cannot be smuggled past the dial-time recheck.
    pub(crate) fn permits_target(&self, host: &str) -> bool {
        Self::permits(host, &self.targets)
    }

    pub(crate) fn refusal(&self, host: &str, target: bool) -> Result<(), ReasonKind> {
        let allowed = if target {
            self.permits_target(host)
        } else {
            self.permits_bind(host)
        };
        if allowed {
            Ok(())
        } else {
            Err(ReasonKind::Policy)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("summrise-allowlist-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the fixture directory");
        dir
    }

    #[test]
    fn absent_and_malformed_files_fail_closed() {
        let empty = dir("absent");
        let list = Allowlist::load(&empty);
        assert!(
            !list.permits_bind("10.10.61.83"),
            "absent allowlist refuses a far host"
        );
        assert!(list.permits_bind("127.0.0.1"), "loopback is always allowed");
        assert_eq!(list.refusal("10.10.61.83", false), Err(ReasonKind::Policy));
        let _ = std::fs::remove_dir_all(&empty);

        let broken = dir("broken");
        std::fs::write(broken.join(ALLOWLIST_FILE), b"{not json").expect("the fixture");
        let list = Allowlist::load(&broken);
        assert_eq!(list.refusal("10.10.61.83", true), Err(ReasonKind::Policy));
        let _ = std::fs::remove_dir_all(&broken);
    }

    #[test]
    fn a_listed_literal_ip_is_allowed_and_a_wildcard_never_is() {
        let home = dir("listed");
        std::fs::write(
            home.join(ALLOWLIST_FILE),
            r#"{"version":1,"bind_hosts":["10.10.61.83"],"target_hosts":["100.64.0.9"]}"#,
        )
        .expect("the fixture");
        let list = Allowlist::load(&home);
        assert!(list.permits_bind("10.10.61.83"));
        assert!(list.permits_target("100.64.0.9"));
        assert!(
            !list.permits_bind("0.0.0.0"),
            "a wildcard is never allowlisted"
        );
        assert!(
            !list.permits_bind("10.0.0.0/8"),
            "a CIDR is never allowlisted"
        );
        assert!(
            !list.permits_target("10.10.61.83"),
            "bind and target lists are separate"
        );
        assert_eq!(list.refusal("192.168.1.1", true), Err(ReasonKind::Policy));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_future_version_is_an_empty_list_not_a_guess() {
        let home = dir("future");
        std::fs::write(
            home.join(ALLOWLIST_FILE),
            r#"{"version":2,"bind_hosts":["10.10.61.83"]}"#,
        )
        .expect("the fixture");
        let list = Allowlist::load(&home);
        assert_eq!(list.refusal("10.10.61.83", false), Err(ReasonKind::Policy));
        let _ = std::fs::remove_dir_all(&home);
    }
}
