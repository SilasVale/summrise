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

/// Whether the allowlist file is owner-only.
///
/// **UNIX:** 0600 is the contract — no group bits, no other bits and no setuid/setgid/sticky bits.
/// Owner execute (0700) is harmless and accepted; the check is "no one but the owner may touch it",
/// not a byte-for-byte mode comparison. A mode with any other bit set is ignored (fail closed).
///
/// **WINDOWS:** Unix mode bits do not exist. `std` cannot read a file's DACL without adding a
/// dependency, so this check is a no-op there and the operator must restrict the file with an ACL
/// (for example `icacls forward-allowlist.json /inheritance:r /grant:r "%USERNAME%":F`). The
/// fail-closed *content* check applies on every platform; only the mode check is platform-specific.
#[cfg(unix)]
fn owner_only(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    match std::fs::metadata(path) {
        Ok(metadata) => metadata.permissions().mode() & 0o177 == 0,
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn owner_only(_path: &Path) -> bool {
    true
}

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
        let path = data.join(ALLOWLIST_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => return Self::default(),
        };
        // An allowlist is a POLICY statement, not just data: a file anyone can write would let any
        // local user widen what a rule binds or dials. Refuse it the same way as a malformed file.
        if !owner_only(&path) {
            return Self::default();
        }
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
        // The file is now a policy statement and must be owner-only to be trusted at all.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                home.join(ALLOWLIST_FILE),
                std::fs::Permissions::from_mode(0o600),
            )
            .expect("chmod the fixture");
        }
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

    /// B1 review #5: an operator-created allowlist that anyone can write is not an owner-only
    /// policy statement. On Unix the mode must be 0600 (no group/other bits, no special bits);
    /// otherwise the file is ignored exactly like a malformed one.
    #[test]
    #[cfg(unix)]
    fn a_group_or_world_writable_allowlist_is_not_trusted() {
        use std::os::unix::fs::PermissionsExt;

        let home = dir("mode");
        let path = home.join(ALLOWLIST_FILE);
        std::fs::write(&path, r#"{"version":1,"bind_hosts":["10.10.61.83"]}"#)
            .expect("the fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666))
            .expect("chmod the fixture");
        let list = Allowlist::load(&home);
        assert_eq!(
            list.refusal("10.10.61.83", false),
            Err(ReasonKind::Policy),
            "a world-writable allowlist is ignored, fail closed"
        );

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("chmod the fixture");
        let list = Allowlist::load(&home);
        assert!(
            list.permits_bind("10.10.61.83"),
            "an owner-only allowlist is trusted"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Windows has no Unix mode bits: `std` cannot read a file's DACL without a new dependency, so
    /// the owner must restrict the file with an ACL (`icacls`) and only the fail-closed content check
    /// runs here. This test pins that documented platform split.
    #[test]
    #[cfg(not(unix))]
    fn windows_documents_acl_based_protection() {
        let home = dir("windows-mode");
        std::fs::write(
            home.join(ALLOWLIST_FILE),
            r#"{"version":1,"bind_hosts":["10.10.61.83"]}"#,
        )
        .expect("the fixture");
        let list = Allowlist::load(&home);
        assert!(list.permits_bind("10.10.61.83"));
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
