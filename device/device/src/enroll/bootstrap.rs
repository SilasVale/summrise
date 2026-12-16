//! The console-bootstrap file: enrol once from a deployment-written document.

use std::ffi::OsString;
use std::path::Path;

use super::{enroll, parse_enroll_args, EnrollError, EnrollInvocation, Enrollment};

/// The mode the entry point calls: parse the arguments and enrol.
/// The file a deployment leaves when it cannot pass a code on a command line.
pub(crate) const BOOTSTRAP_FILE: &str = "console-bootstrap.json";

/// What such a file says.
#[derive(serde::Deserialize)]
struct Bootstrap {
    /// The hub entry base URL this machine enrolls through.
    url: String,
    /// The one-time code the operator minted for this machine.
    code: String,
    /// The operator's statement that the console lives on a trusted plaintext tunnel.
    #[serde(default)]
    allow_plaintext: bool,
    /// Replace an existing registration instead of refusing.
    #[serde(default)]
    force: bool,
}

/// Enrol from `<data>/console-bootstrap.json`, once, when the deployment left one.
///
/// A command line is a poor place for a URL: NSIS's own option parser cuts `http://…` at the second
/// slash, and every deployment tool quotes differently. A file has none of those problems, works the
/// same for a hand install and a fleet tool, and deletes itself on success so a restart cannot enrol
/// twice. A failed attempt keeps the file and says why — the code may simply have expired.
pub(crate) async fn enroll_from_bootstrap(
    data: &Path,
    _install: &Path,
) -> Option<Result<Enrollment, EnrollError>> {
    let path = data.join(BOOTSTRAP_FILE);
    let bytes = std::fs::read(&path).ok()?;
    let parsed: Bootstrap = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(error) => return Some(Err(EnrollError::Bootstrap(error.to_string()))),
    };
    let invocation = EnrollInvocation {
        hub_url: parsed.url,
        code: parsed.code,
        data: data.to_path_buf(),
        force: parsed.force,
        allow_plaintext: parsed.allow_plaintext,
    };
    let outcome = enroll(&invocation).await;
    if outcome.is_ok() {
        let _ = std::fs::remove_file(&path);
    }
    Some(outcome)
}

pub(crate) async fn enroll_from_args(args: &[OsString]) -> Result<Enrollment, EnrollError> {
    let invocation = parse_enroll_args(args)?;
    enroll(&invocation).await
}
