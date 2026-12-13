//! PrincipalAssertion v1 and HolderProof v1: the inert wire shapes of a portable principal
//! identity, and the canonical-JSON helper both ends of a holder proof agree on.
//!
//! This is a wire type only - nothing calls it in this slice. The console mints an assertion, the
//! client signs a proof with a holder key it keeps, and the device verifies both in later slices;
//! the one `summrise_core::auth::authorize` call at the target stays the only authorization
//! decision. An assertion is an identity and workspace-membership fact, never a second policy.
//!
//! Three rules hold for every reader here:
//!
//! * **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not
//!   know, and inside a present principal member an absent `v` is not the legacy shape - the
//!   member itself is new, so it is an unsupported version, not a value to guess at.
//! * **Serde is not the check.** Every field is re-validated on read: ids are exactly the
//!   lowercase hex length the design names, services are parsed [`ServiceName`]s with no
//!   duplicates, and the lifetime is re-checked against [`MAX_ASSERTION_TTL_MS`].
//! * **One authority credential per frame.** A value carrying an assertion together with a grant
//!   or a token is `Malformed`; dual-read is either shape or the other, never both.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::service::ServiceName;
use crate::{GrantEnvelope, TokenScope};

mod assertion;

pub use assertion::*;

mod proof;

pub use proof::*;

mod credential;

pub use credential::*;

mod actor;

pub use actor::*;

mod wire;

pub use wire::*;

mod canonical;

pub use canonical::*;
