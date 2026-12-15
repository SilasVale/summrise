//! Subkey-only minting duties: assertion, grant, enrollment, route, and the control-state
//! fact. Every signer passes the one protocol chain helper; a broken or epoch-mismatched
//! subkey is a closed refusal, never a root fallback (this role holds no root seed).

pub mod assertion;
pub mod control_fact;
pub mod control_plane;
pub mod grants;
