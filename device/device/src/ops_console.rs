//! Device-side names the browser and mesh ingress rows share.
//!
//! The old console `/ops/frames` grant admission retired with the Ops workspace (S5 P2); what
//! remains is the principal-credential header the entry browser doors read and the two ingress
//! audit rows a dialed call leaves (used by mesh and S4).

mod headers;

pub(crate) use headers::PRINCIPAL_CREDENTIAL_HEADER;

mod ingress;

pub(crate) use ingress::{ingress_refused_row, ingress_row};
