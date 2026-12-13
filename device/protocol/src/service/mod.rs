//! Service names: the bounded label a device registers with the console's service directory.
//!
//! A service name is one DNS-like name: lowercase ASCII letters, digits, `-` and `.`, at most
//! [`MAX_SERVICE_NAME_LEN`] bytes. `.` separates segments and no segment may be empty, so a name can
//! never carry `..`, a leading dot or a trailing dot - a directory keys and joins by these names,
//! and a traversal-shaped one is the input that must never reach it.
//!
//! The type is the validation: the only ways in are [`ServiceName::parse`] and the `TryFrom` impls,
//! so every `ServiceName` in the process is already bounded and character-checked, and serde
//! deserialization re-applies the same rules instead of trusting the wire.

mod service_name;
mod service_ref;
mod service_registration;
mod service_uri;
mod uri_scheme;

pub use service_name::*;
pub use service_ref::*;
pub use service_registration::*;
pub use service_uri::*;
pub use uri_scheme::*;

/// The longest service name accepted, in bytes.
pub const MAX_SERVICE_NAME_LEN: usize = 64;

/// The most service names one registration carries on the wire.
///
/// The console's directory has the same per-device ceiling, so a registration this bound accepts
/// is never refused for its length alone; the bound exists so a frame cannot make the reader hold
/// an unbounded list before the directory ever sees it.
pub const MAX_SERVICES_PER_REGISTRATION: usize = 64;

/// The registration shape this build writes.
pub const SERVICE_REGISTRATION_VERSION: u8 = 1;

/// The `ServiceRef` shape this build writes.
pub const SERVICE_REF_VERSION: u8 = 1;
