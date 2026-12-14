//! The persisted rule document and the typed errors rule operations return.
//!
//! Extracted from `forward.rs`; the parent re-exports `ForwardError`, so its
//! public path and behavior are unchanged.

use super::*;

/// The persisted document: one array, so a future version can add siblings without moving `rules`.
#[derive(Serialize, Deserialize)]
pub(super) struct Persisted {
    pub(super) rules: Vec<Rule>,
}

/// Why a rule operation was refused or failed.
#[derive(Debug)]
pub enum ForwardError {
    /// The table already holds [`RULES_MAX`] rules.
    TooManyRules {
        /// The cap.
        max: usize,
    },
    /// Another rule already owns the address this one would bind.
    AddressTaken {
        /// The address both rules name.
        listen: String,
        /// The rule already holding it.
        incumbent: String,
    },
    /// A parsed rule was refused.
    Refused {
        /// The sentence the parser produced.
        message: String,
    },
    /// The filesystem refused a read or a write.
    Io(std::io::Error),
}

impl fmt::Display for ForwardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ForwardError::TooManyRules { max } => write!(
                f,
                "this device carries at most {max} forward rules; remove one before adding another \
                 (a forward is a listening port and an SSH hop, so the cap is small on purpose)"
            ),
            ForwardError::AddressTaken { listen, incumbent } => write!(
                f,
                "{listen} is already listened on by rule \"{incumbent}\": two rules cannot own one \
                 address, because the second binds nothing while the table shows it as configured"
            ),
            ForwardError::Refused { message } => f.write_str(message),
            ForwardError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ForwardError {}
