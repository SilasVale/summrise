use base64::engine::general_purpose::STANDARD_NO_PAD;
use base64::Engine as _;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

mod profile;

pub use profile::*;

mod grant;

pub use grant::*;

mod validate;

pub(crate) use validate::*;

mod store;

pub use store::*;

mod error;

pub use error::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SshProfileDocument {
    version: u32,
    profiles: Vec<SshProfile>,
}

#[cfg(test)]
mod tests;
