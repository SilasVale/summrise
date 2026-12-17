//! The one-shot enrolment mode: register this device with the operator's console.
//!
//! The console's registration contract is `POST /devices` with
//! `{id, public_key, code, ts_ms, signature}`, where the signature is the device identity's
//! Ed25519 signature over exactly `register\n{id}\n{code}\n{ts_ms}`. The identity is the same
//! `<data>/identity.key` the mesh uses, so one key is this device's name on both remote paths.
//!
//! On a 200 the mode writes the two files the serving app already reads: the registration
//! response as `<data>/console-token.json`, and the mesh/files facts of `<data>/console.json`
//! merged into whatever the file already carries (the retired `url`, `token_file` and
//! `allow_plaintext` members are dropped: the enrollment URL is a one-request argument and 2.2.0
//! persists no hub origin). Both are owner-only on Unix, SYSTEM/Administrators-only on Windows
//! (`summrise_winsec`, with the DACL read back), and written through a random temporary sibling
//! and a rename, so a crash leaves either the previous file or the complete new one.
//!
//! The console URL follows the release path's transport rule: `https` unless the host is loopback,
//! with no userinfo, query or fragment. The registration carries the one-time code and its answer the
//! long-lived channel token, so plain `http` to a remote console would put both on the wire.
//!
//! Exit codes are the mode's contract: 0 enrolled, 2 usage (a missing argument or a URL that is not
//! an absolute https URL, or a loopback `http` one), 1 every refusal (a spent code, an unreachable
//! console, a signature the console refused, or an existing token file without `--force`).

use summrise_protocol::enrollment::Enrollment as WireEnrollment;

mod args;
mod boot;
mod bootstrap;
mod credential;
mod error;
mod flow;
mod transport;
mod types;
mod wire;

use types::TOKEN_FILE;

pub(crate) use types::{EnrollInvocation, Enrollment};

pub(crate) use error::{ConsoleRefusal, EnrollError};

use wire::{ErrorBody, RegisterBody, RegisterResponse};

pub(crate) use flow::enroll;

#[cfg(test)]
use flow::enroll_with_key;

pub(crate) use credential::verify_credential_chained;

use credential::TokenFile;

use transport::{devices_url, parse_hub_url, read_body, request};

pub(crate) use args::parse_enroll_args;

use args::{is_hex_64, merge_deployment_link, read_deployment_link, write_private};

pub(crate) use boot::load as load_boot_credential;
pub(crate) use bootstrap::{enroll_from_args, enroll_from_bootstrap};

#[cfg(test)]
mod tests;
