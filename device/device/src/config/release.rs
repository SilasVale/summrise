//! The release facts the running build was started from, as the signed baseline sidecar
//! names them on the child's argv.

use summrise_release::Channel;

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

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::super::*;
    use super::*;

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
}
