//! `summrise-release sign` — the offline half of distribution (design §4.4, §6).
//!
//! The command is parsed by hand on purpose: the workspace has no argument-parsing dependency, and
//! the signer's one command is small enough that a typed `CliError` is clearer than a framework.
//! The signing seed never appears in `argv`; `--key-file` names a 0600 file whose contents the
//! signer reads and never prints. Offline verification accepts only a caller-trusted public key.

use std::fmt;
use std::process::ExitCode;

use summrise_release::{
    ArtifactVerificationError, DocumentVerificationError, RevokeError, SignError,
};

mod commands;

use commands::{keygen, pubkey, revoke, sidecar, sign, verify_artifact, verify_document};

const SIGN_USAGE: &str = "usage: summrise-release sign --key-file <hex-seed-file> \
                          --artifact <file> --version X.Y.Z --channel stable|canary \
                          --url <url> --min-version X.Y.Z --out <path> \
                          [--allow-plaintext]";

const REVOKE_USAGE: &str = "usage: summrise-release revoke --key-file <hex-seed-file> \
                            (--document <release.json> | --version X.Y.Z --sha256 <hex>) \
                            [--reason <text>] [--from <revocations.json>] --out <path>";

const SIDECAR_USAGE: &str = "usage: summrise-release sidecar --key-file <hex-seed-file> \
                             --artifact <file> --version X.Y.Z --channel stable|canary \
                             --out <path>";

const VERIFY_ARTIFACT_USAGE: &str = "usage: summrise-release verify-artifact --artifact <file> \
    --sidecar <file> --public-key <64-hex-public-key> --version X.Y.Z --channel stable|canary\n\
    Verifies signed bytes/version/channel; does not establish installer kind or installation.";

const VERIFY_DOCUMENT_USAGE: &str = "usage: summrise-release verify-document --document <file> \
    --public-key <64-hex-public-key> --version X.Y.Z --channel stable|canary\n\
    Verifies native policy/artifact signatures, freshness and expected version/channel; \
    does not verify payload bytes or installation state.";

const PUBKEY_USAGE: &str = "usage: summrise-release pubkey --key-file <hex-seed-file>";

const KEYGEN_USAGE: &str = "usage: summrise-release keygen --out <new-seed-file>";

const USAGE: &str = "usage: summrise-release sign ...   (see --help after the subcommand)\n\
                     usage: summrise-release revoke ...\n\
                     usage: summrise-release sidecar ...\n\
                     usage: summrise-release verify-artifact ...\n\
                     usage: summrise-release verify-document ...\n\
                     usage: summrise-release pubkey ...\n\
                     usage: summrise-release keygen ...";

#[derive(Debug)]
enum CliError {
    MissingCommand,
    UnknownCommand(String),
    NonUnicode,
    MissingFlag(&'static str),
    DuplicateFlag(&'static str),
    MissingValue(&'static str),
    UnknownFlag(String),
    UnexpectedArgument(String),
    InvalidChannel(String),
    InvalidVersion(String),
    InvalidSha256(String),
    InvalidPublicKey,
    VerifyArtifact(ArtifactVerificationError),
    VerifyDocument(DocumentVerificationError),
    ConflictingSource,
    Sign(SignError),
    Revoke(RevokeError),
}

impl CliError {
    fn is_usage(&self) -> bool {
        match self {
            CliError::Sign(_) | CliError::VerifyArtifact(_) | CliError::VerifyDocument(_) => false,
            CliError::Revoke(error) => error.is_usage(),
            _ => true,
        }
    }

    fn exit_code(&self) -> u8 {
        if self.is_usage() {
            2
        } else {
            1
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliError::MissingCommand => f.write_str(
                "missing the `sign`, `revoke`, `sidecar`, `verify-artifact`, `verify-document`, `pubkey` or `keygen` subcommand",
            ),
            CliError::UnknownCommand(command) => {
                write!(
                    f,
                    "unknown subcommand {command:?}; expected `sign`, `revoke`, `sidecar`, `verify-artifact`, `verify-document`, `pubkey` or `keygen`"
                )
            }
            CliError::NonUnicode => f.write_str("an argument is not valid UTF-8"),
            CliError::MissingFlag(flag) => write!(f, "missing required flag {flag}"),
            CliError::DuplicateFlag(flag) => write!(f, "flag {flag} is given more than once"),
            CliError::MissingValue(flag) => write!(f, "flag {flag} needs a value"),
            CliError::UnknownFlag(flag) => write!(f, "unknown flag {flag}"),
            CliError::UnexpectedArgument(argument) => {
                write!(f, "unexpected argument {argument:?}")
            }
            CliError::InvalidChannel(channel) => {
                write!(f, "unknown channel {channel:?}; expected stable or canary")
            }
            CliError::InvalidVersion(version) => {
                write!(
                    f,
                    "the release version {version:?} is not major.minor.patch"
                )
            }
            CliError::InvalidSha256(sha256) => {
                write!(f, "the artifact sha256 {sha256:?} is not 64 hex characters")
            }
            CliError::InvalidPublicKey => f.write_str(
                "the public key is not a valid 64-hex-character Ed25519 public key",
            ),
            CliError::VerifyArtifact(error) => write!(f, "cannot verify the artifact: {error}"),
            CliError::VerifyDocument(error) => write!(f, "cannot verify the document: {error}"),
            CliError::ConflictingSource => {
                f.write_str("give either --document or --version/--sha256, not both")
            }
            CliError::Sign(error) => write!(f, "cannot sign the release: {error}"),
            CliError::Revoke(error) => write!(f, "cannot revoke the release: {error}"),
        }
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CliError::Sign(error) => Some(error),
            CliError::Revoke(error) => Some(error),
            CliError::VerifyArtifact(error) => Some(error),
            CliError::VerifyDocument(error) => Some(error),
            _ => None,
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("summrise-release: {error}");
            if error.is_usage() {
                eprintln!("{USAGE}");
            }
            ExitCode::from(error.exit_code())
        }
    }
}

fn run() -> Result<(), CliError> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next().ok_or(CliError::MissingCommand)?;
    let command = command.to_str().ok_or(CliError::NonUnicode)?;

    match command {
        "sign" => sign(args),
        "revoke" => revoke(args),
        "sidecar" => sidecar(args),
        "verify-artifact" => verify_artifact(args),
        "verify-document" => verify_document(args),
        "pubkey" => pubkey(args),
        "keygen" => keygen(args),
        "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(CliError::UnknownCommand(other.to_owned())),
    }
}
