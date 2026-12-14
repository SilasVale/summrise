//! The typed refusal of a command line that cannot produce a [`Config`].
//!
//! Kept apart from the assembly that raises it and the files that persist it: every variant is
//! data, so the entry point can print it and the tests can match on it instead of on English.

use std::fmt;
use std::path::PathBuf;

/// Why a command line could not produce a [`Config`](super::Config).
///
/// Every variant is data: the entry point prints it, and the tests match on it instead of on
/// English.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Neither the flag nor its environment variable was given.
    Missing {
        /// The flag's spelling, for the message.
        option: &'static str,
        /// The environment variable that would have supplied it.
        env: &'static str,
    },
    /// A value was given but is not the type the flag needs.
    Invalid {
        /// The flag's spelling, for the message.
        option: &'static str,
        /// The value as given. A port is not a secret; no other flag's value is ever printed.
        value: String,
        /// What the flag would have accepted.
        expected: &'static str,
    },
    /// An argument that is not one of the flags.
    UnknownArgument(String),
    /// A flag with no value after it.
    MissingValue(&'static str),
    /// The launcher's persisted console link could not be used.
    ConsoleFile {
        /// `<data>/console.json`.
        path: PathBuf,
        /// Why it was refused (an I/O or parse error, an insecure mode, a missing field).
        detail: String,
    },
    /// The persisted entry door configuration could not be used.
    EntryFile {
        /// `<data>/entry.json`.
        path: PathBuf,
        /// Why it was refused (an I/O or parse error, an insecure mode, an invalid value).
        detail: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing { option, env } => {
                write!(f, "missing {option} (or the {env} environment variable)")
            }
            ConfigError::Invalid {
                option,
                value,
                expected,
            } => write!(f, "{option} expects {expected}, got '{value}'"),
            ConfigError::UnknownArgument(argument) => write!(f, "unknown argument '{argument}'"),
            ConfigError::MissingValue(option) => write!(f, "{option} needs a value"),
            ConfigError::ConsoleFile { path, detail } => {
                write!(
                    f,
                    "cannot use the console link {}: {detail}",
                    path.display()
                )
            }
            ConfigError::EntryFile { path, detail } => {
                write!(
                    f,
                    "cannot use the entry door configuration {}: {detail}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for ConfigError {}
