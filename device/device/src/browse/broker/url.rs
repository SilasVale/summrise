//! URL policy: scheme, host, private/link-local ranges and the operator allowlist.
//!
//! Extracted from `broker.rs`; the parent imports the policy entry points, so the
//! navigation and read paths call the same checks as before.

use super::*;

/// The one URL policy: scheme, host, private/link-local ranges and an operator allowlist hook.
/// Loopback (the device panel) is always allowed; `SUMMRISE_BROWSE_ALLOW_HOSTS` adds more hosts.
pub(super) fn validate_url(url: &str) -> ApiResult<()> {
    let extra = std::env::var(ALLOW_HOSTS_ENV)
        .unwrap_or_default()
        .split([',', ' ', ';'])
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    validate_url_with(url, &extra)
}

pub(super) fn validate_url_with(url: &str, extra_hosts: &[String]) -> ApiResult<()> {
    let lower = url.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(ApiError::bad(
            "url_scheme",
            "only http and https URLs are allowed (file:, data:, chrome:, devtools: and javascript: are refused)",
        ));
    }
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| ApiError::bad("url_policy", "the URL could not be parsed"))?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(ApiError::bad(
            "url_policy",
            "URL credentials are not allowed",
        ));
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| ApiError::bad("url_policy", "the URL has no host"))?;
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    // "Device itself" means the panel/CDP bind addresses only. IpAddr::is_loopback() would
    // admit all of 127.0.0.0/8 (and every IPv6 loopback), which this policy classifies as
    // private and must refuse unless explicitly allowed.
    let loopback =
        host == "localhost" || host.ends_with(".localhost") || host == "127.0.0.1" || host == "::1";
    let listed = extra_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&host));
    if private_or_link_local(&host) && !loopback && !listed {
        return Err(ApiError::bad(
            "url_host",
            "private, link-local or metadata addresses are refused unless explicitly allowed",
        ));
    }
    // An operator allowlist is a ceiling, not just extra examples: a public host outside it is
    // refused when one is configured. With no list, public HTTP(S) hosts remain reachable.
    if !extra_hosts.is_empty() && !loopback && !listed {
        return Err(ApiError::bad(
            "url_host",
            "the host is not on the browse allowlist",
        ));
    }
    Ok(())
}

fn private_or_link_local(host: &str) -> bool {
    let Ok(address) = host.parse::<IpAddr>() else {
        return false;
    };
    match address {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            a == 0
                || a == 10
                || a == 127
                || a >= 224
                || (a == 169 && b == 254)
                || (a == 172 && (16..=31).contains(&b))
                || (a == 192 && b == 168)
                || (a == 100 && (64..=127).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4() {
                return private_or_link_local(&v4.to_string());
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || first & 0xfe00 == 0xfc00
                || first & 0xffc0 == 0xfe80
        }
    }
}
