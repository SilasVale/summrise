//! The real probe and the staging handoff: verify the signed document, stage the release,
//! and hand it to whatever installs it on this layout.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use summrise_core::State;

use crate::update_source::UpdateSource;
use crate::updater::{self, UpdateConfig, UpdateError};

use super::{Probe, ProbeFuture};

/// The real probe: verify the signed document, stage the release, hand it to the launcher.
pub(super) fn live_probe(
    install: PathBuf,
    data: PathBuf,
    source: UpdateSource,
    cfg: UpdateConfig,
    supervised: bool,
    port: u16,
) -> Probe {
    Arc::new(move |state: State| {
        let install = install.clone();
        let data = data.clone();
        let source = source.clone();
        Box::pin(async move {
            let pubkey = crate::update::release_pubkey().map_err(UpdateError::Key)?;
            let policy = updater::ReinstallPolicy {
                rolled_back: &state.rolled_back,
                force_reinstall: None,
            };
            let outcome = updater::check_update_with(
                &source.url,
                None,
                source.channel,
                &state.install.version,
                &install,
                &cfg,
                policy,
                &pubkey,
            )
            .await?;
            complete_probe(outcome, &install, &data, supervised, port)
        }) as ProbeFuture
    })
}

/// Complete the probe by handing any staged release to the installer.
pub(super) fn complete_probe(
    outcome: updater::CheckOutcome,
    install: &Path,
    data: &Path,
    supervised: bool,
    port: u16,
) -> Result<(), UpdateError> {
    // A STAGED RELEASE IS NOT AN UPDATE UNTIL IT IS HANDED OFF.
    if let updater::CheckOutcome::Staged(staged) = outcome {
        hand_off_after_staging(install, data, &staged, supervised, port)
            .map_err(UpdateError::Stage)?;
    }
    Ok(())
}

/// Hand a release the stager has just written to whatever installs it on this layout.
pub(crate) fn hand_off_after_staging(
    install: &Path,
    data: &Path,
    staged: &crate::update::StagedRelease,
    supervised: bool,
    port: u16,
) -> Result<(), crate::update::StageError> {
    let options = crate::update::HandoffOptions::pointer()
        .with_data(Some(data.to_path_buf()))
        .with_port(Some(port));
    match crate::update::hand_off(install, staged, &options) {
        Ok(crate::update::Handoff::Swap { .. }) => {
            eprintln!(
                "summrise-device: staged {} and asked the supervisor for the swap",
                staged.version
            );
            Ok(())
        }
        Ok(crate::update::Handoff::Installed { .. }) => {
            eprintln!(
                "summrise-device: staged {} and installed it; {}",
                staged.version,
                if supervised {
                    "restarting from the new pointer"
                } else {
                    "a restart is required to run it"
                }
            );
            if supervised {
                crate::restart::exit_soon()();
            }
            Ok(())
        }
        Err(error) => {
            eprintln!(
                "summrise-device: staged {} but cannot install it: {error}",
                staged.version
            );
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::test_support::TempDir;

    #[test]
    fn a_missing_versioned_artifact_reaches_the_probe_error() {
        let dir = TempDir::new("update-check-missing-artifact");
        let install = dir.join("install");
        let version = install.join(crate::update::VERSIONS_DIR).join("2.0.1");
        let exe = version.join(crate::update::APP_EXE);
        let sidecar = version.join(crate::update::VERSION_SIDECAR);
        let staged = crate::update::StagedRelease {
            version: "2.0.1".to_owned(),
            sha256: "ab".repeat(32),
            staged: crate::update::Staged::Version {
                dir: version.clone(),
                sidecar: sidecar.clone(),
            },
        };

        let result = complete_probe(
            updater::CheckOutcome::Staged(staged),
            &install,
            &dir.join("data"),
            false,
            18_080,
        );

        assert!(
            matches!(&result, Err(UpdateError::Stage(crate::update::StageError::MissingArtifact(path))) if path == &exe),
            "the original missing-artifact error reaches the probe: {result:?}"
        );
        assert!(!exe.exists());
        assert!(!sidecar.exists());
        assert!(!version.exists(), "the handoff creates no staged version");
        assert!(!install.join(crate::store::SWAP_REQUEST_FILE).exists());
    }

    #[test]
    fn an_up_to_date_probe_completion_needs_no_handoff() {
        let dir = TempDir::new("update-check-up-to-date");
        let install = dir.join("install");

        complete_probe(
            updater::CheckOutcome::UpToDate,
            &install,
            &dir.join("data"),
            false,
            18_080,
        )
        .expect("an up-to-date probe needs no handoff");

        assert!(!install.join(crate::update::STAGED_EXE).exists());
        assert!(!install.join(crate::update::STAGED_SIDECAR).exists());
        assert!(!install.join(crate::store::SWAP_REQUEST_FILE).exists());
        assert!(!install.exists(), "nothing creates an install for a no-op");
    }

    #[test]
    fn a_staged_legacy_release_asks_the_supervisor_for_the_swap() {
        let dir = TempDir::new("update-check-handoff");
        let staged =
            crate::update::StagedRelease::pair(&dir.join("install"), "2.0.1", "ab".repeat(32));
        hand_off_after_staging(
            &dir.join("install"),
            &dir.join("data"),
            &staged,
            false,
            18_080,
        )
        .expect("the staged legacy release is handed to the supervisor");
        let request = std::fs::read(dir.join("install").join(crate::store::SWAP_REQUEST_FILE))
            .expect("the supervisor is asked; a staged release alone is not an update");
        let parsed: serde_json::Value =
            serde_json::from_slice(&request).expect("the request is JSON");
        assert_eq!(parsed["version"], "2.0.1");
        assert_eq!(parsed["sha256"], "ab".repeat(32));
        assert!(parsed["requested_at_ms"].as_u64().is_some_and(|ms| ms > 0));
    }
}
