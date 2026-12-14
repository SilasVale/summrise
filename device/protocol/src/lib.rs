//! The wire between a console and a device: the frame a console sends, and the answer it gets back.
//!
//! **ONE TYPE PER FIELD, AND BOTH SIDES READ IT.** The device parses [`Frame`]; the console builds it
//! and parses [`Answer`]. A field renamed here is a field renamed on both sides, and a golden fixture
//! (see `tests/`) fails before a build can ship a wire only one side understands.
//!
//! The frame is `{"id", "mcp"|...}`, and the answer is `{"id", "result"|"error", "journal_seq"?}`.
//! Optional members are omitted, not sent as `null`: a `null` is a value a reader cannot tell from a
//! field it has not learned yet.

pub use summrise_core::grant::GrantEnvelope;

pub mod directory;

pub mod service;

pub mod enrollment;

pub mod resolve;

pub mod principal;

pub mod route;

pub mod subkey;

pub mod revocations;

mod frame;

pub use frame::Frame;

mod entry;

pub use entry::{
    EntryCall, EntryCallError, EntryReply, ENTRY_CALL_VERSION, ENTRY_OP_EXCHANGE,
    ENTRY_OP_HTTP_REQUEST, ENTRY_OP_REFRESH, ENTRY_OP_ROUTE_GRANT, ENTRY_OP_STREAM_REQUEST,
    MAX_ENTRY_BODY_BYTES, MAX_ENTRY_HTTP_BODY_BYTES, MAX_ENTRY_HTTP_REPLY_BYTES,
    MAX_ENTRY_STREAM_BODY_BYTES, MAX_ENTRY_STREAM_CHUNK_BYTES, MAX_ENTRY_STREAM_UP_BYTES,
};

mod answer;

pub use answer::{Answer, Body};

mod token_scope;

pub use token_scope::{
    TokenRole, TokenScope, TokenScopeClaims, TokenScopeError, MAX_TOKEN_SCOPE_SERVICES,
    TOKEN_SCOPE_VERSION,
};

mod control;

pub use control::{
    ControlStateError, ControlStateV1, EventsSubscribe, Subscribe, Unsubscribe,
    CONTROL_STATE_VERSION,
};

mod entry_stream;

pub use entry_stream::{EntryStreamFrame, EntryStreamUp, StreamKind};

pub use enrollment::{
    Enrollment, EnrollmentEnvelope, EnrollmentError, EnrollmentV1, ENROLLMENT_VERSION,
};

pub use resolve::{
    Resolution, ResolveHolder, ResolveReply, ResolveRequest, ResolveRequestV1, ResolveWireError,
    MAX_RESOLVE_HOLDERS, RESOLVE_VERSION,
};

pub use principal::{
    canonical_json, AssertionEnvelope, Audience, AuthorityCredential, HolderProof, Policy,
    PrincipalAssertion, PrincipalCredential, PrincipalWireError, ProofEnvelope, Role,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS, MAX_CREDENTIAL_BYTES, MAX_SERVICES, PROOF_VERSION,
};

pub use route::{
    CandidateKind, RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1,
    MAX_ROUTE_CANDIDATES, MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};

pub use subkey::{sign_subkey, SubkeyCertificate, SubkeyError, MAX_SUBKEY_CERT_AGE_MS};

pub use revocations::{
    PeerRevocationsV1, RevocationsError, MAX_REVOKED_PEERS, REVOCATIONS_VERSION,
};

pub use directory::{
    DirectoryError, DirectoryQuery, DirectoryRegistration, DirectoryResolution, DIRECTORY_VERSION,
    MAX_DIRECTORY_CANDIDATES,
};

pub use service::{
    ServiceName, ServiceNameError, ServiceRef, ServiceRegistration, ServiceUri, ServiceUriError,
    UriScheme, MAX_SERVICES_PER_REGISTRATION, MAX_SERVICE_NAME_LEN, SERVICE_REF_VERSION,
    SERVICE_REGISTRATION_VERSION,
};

/// Exactly `bytes` ASCII characters from `[0-9a-f]`.
///
/// This is the crate's one hex-shape check: the entry, control and token-scope modules all read
/// ids, signatures and epochs through it, so it stays at the crate root rather than in any one of
/// them.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
