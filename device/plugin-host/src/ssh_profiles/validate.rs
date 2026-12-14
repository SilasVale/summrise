//! Field and prefix validation: what a profile id, a remote argument, a host key and an
//! executable prefix must look like.
//!
//! Split from `ssh_profiles.rs` (third cut). `super::*` brings the parent imports.

use super::*;

pub(crate) fn check_prefix(
    prefix: &[String],
    executables: &BTreeSet<&String>,
) -> Result<(), SshProfileError> {
    let Some(executable) = prefix.first() else {
        return Err(SshProfileError::invalid("grants.prefixes"));
    };
    if !executables.contains(executable) || prefix.iter().any(|arg| !valid_remote_arg(arg)) {
        return Err(SshProfileError::invalid("grants.prefixes"));
    }
    Ok(())
}

pub(crate) fn prefixes_overlap(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

pub(crate) fn valid_id(value: &str) -> bool {
    (3..=64).contains(&value.len())
        && value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

pub(crate) fn valid_remote_arg(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

pub(crate) fn valid_host_key(value: &str) -> bool {
    let Some(fingerprint) = value.strip_prefix("SHA256:") else {
        return false;
    };
    if fingerprint.len() != 43 || fingerprint.ends_with('=') {
        return false;
    }
    let Ok(decoded) = STANDARD_NO_PAD.decode(fingerprint) else {
        return false;
    };
    decoded.len() == 32 && STANDARD_NO_PAD.encode(decoded) == fingerprint
}
