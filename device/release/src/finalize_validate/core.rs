//! The core of the finalize validators: the trusted pins, the shared error
//! type and the `need`/`refusal` constructors. Extracted verbatim from
//! `finalize_validate.rs` as a split cut; the parent module header keeps
//! the pack/deviation register and re-exports the public names so their
//! module paths are unchanged. `need` and `refusal` are `pub(super)` for
//! the sibling validators.

use std::fmt;

use serde_json::Value;

// The trusted pins below are a port of `scripts/finalize-release.py`: that script is
// the single authority for their values, and this side must never drift from it.
// `trusted_pins_match_python_finalizer` in `tests/finalize_check_cli.rs` parses the
// Python source and fails on any disagreement.
pub const TRUSTED_HELPER: &str = "/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/release-bundle-prep/revision-9/helper/stage-release-bundle.py";
pub const TRUSTED_HELPER_SHA: &str =
    "49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486";
pub const TRUSTED_CLI: &str = "/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/trusted-cli-copy-2/summrise-release";
pub const TRUSTED_CLI_SHA: &str =
    "699b07634285d39cb17d9d27b5bfe44b2182a125622bdedcc5f70fbf45f89764";
pub const TRUSTED_CLI_BYTES: u64 = 1229752;

pub const GENERIC_MESSAGE: &str = "invalid local configuration or operation";

/// The trusted pins `validate_config` compares against. Production defaults
/// are the Python module constants; the seam's `--allow-trusted-injection`
/// switch (pack §5 M-5) may override fields individually.
#[derive(Debug, Clone)]
pub struct TrustedPins {
    pub helper_path: String,
    pub helper_sha256: String,
    pub signer_path: String,
    pub signer_sha256: String,
    pub signer_bytes: Value,
}

impl Default for TrustedPins {
    fn default() -> Self {
        Self {
            helper_path: TRUSTED_HELPER.to_string(),
            helper_sha256: TRUSTED_HELPER_SHA.to_string(),
            signer_path: TRUSTED_CLI.to_string(),
            signer_sha256: TRUSTED_CLI_SHA.to_string(),
            signer_bytes: Value::from(TRUSTED_CLI_BYTES),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FinalizeValidateError {
    /// Python `Refusal` with its message verbatim.
    Refusal(String),
    /// Python catch-all (`except Exception` in `main()`).
    Generic,
}

impl FinalizeValidateError {
    pub fn message(&self) -> String {
        match self {
            Self::Refusal(message) => message.clone(),
            Self::Generic => GENERIC_MESSAGE.to_string(),
        }
    }
}

impl fmt::Display for FinalizeValidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for FinalizeValidateError {}

pub(super) fn refusal(message: impl Into<String>) -> FinalizeValidateError {
    FinalizeValidateError::Refusal(message.into())
}

pub(super) fn need(
    condition: bool,
    message: impl Into<String>,
) -> Result<(), FinalizeValidateError> {
    if condition {
        Ok(())
    } else {
        Err(refusal(message))
    }
}
