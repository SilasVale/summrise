//! Offline validator port of `scripts/finalize-release.py` (py Slice-6, pack
//! `round18/cont-971672ab/l43-py-s6-pack.md`). Only the validator/authority
//! function group is ported (`validate_config`, `precheck_authority`,
//! `validate_authority`, `validate_mapping` plus their helpers); the network
//! publication orchestration in `run()`/`main()` is out of scope (pack §8).
//!
//! Python semantics are reproduced deliberately, including the three numeric
//! classes of pack §2: strict `type(x) is int` fields, equality-typed fields
//! (`True == 1`, `1.0 == 1` pass), and strict `is` boolean fields. A Python
//! `KeyError`/`TypeError`/`AttributeError` inside a validator maps to
//! [`FinalizeValidateError::Generic`], mirroring the catch-all in the Python
//! `main()` (`invalid local configuration or operation`); a `Refusal` maps to
//! [`FinalizeValidateError::Refusal`] with the message verbatim.
//!
//! Known deviation (pack §2/§3-11): `serde_json` without arbitrary precision
//! parses integers outside `u64`/`i64` as `f64`, so equality between two
//! distinct huge integers that round to the same `f64` can pass where Python
//! (unbounded int) refuses, and a strict-int field holding such a literal is
//! refused. Pinned by the `authority_bigint_id_deviation` corpus case.

mod assets;
mod authority;
mod config;
mod core;
mod fullmatch;
mod mapping;
mod paths;
mod py_value;

pub use assets::{names, pin};
pub use authority::{
    authority_message, authority_shas, precheck_authority, validate_authority, AuthorityShas,
};
pub use config::{asset_map, validate_config, AssetEntry};
pub use core::{
    FinalizeValidateError, TrustedPins, GENERIC_MESSAGE, TRUSTED_CLI, TRUSTED_CLI_BYTES,
    TRUSTED_CLI_SHA, TRUSTED_HELPER, TRUSTED_HELPER_SHA,
};
pub use mapping::{native_redirect_allowed, validate_mapping};

pub const ORIGIN: &str = "https://console.saisi.online/installers/releases";
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
