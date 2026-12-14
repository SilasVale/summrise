//! Directory v1: the A3 service-directory registration, query and bounded answer.
//!
//! This is a wire type only - nothing calls it in this slice. The directory that stores
//! registrations and the door that answers queries are later slices; neither shape is ever sent
//! to a device as a call.
//!
//! A [`DirectoryRegistration`] is the directory's per-service index entry: one node, in one
//! workspace, offering one named service under one peer identity, at one grant epoch. It is a
//! distinct shape from [`crate::ServiceRegistration`], which stays the device's announced list of
//! service names on its channel; the directory entry binds that announcement to the workspace,
//! node and peer a lookup may route to.
//!
//! Two §9 rules are enforced here, at the type level:
//!
//! * **Isolation.** A registration answers only a query for its own workspace. [`DirectoryRegistration::validate_against`]
//!   refuses a cross-workspace pair as [`DirectoryError::CrossWorkspace`], and a collection
//!   answer never carries a foreign entry at all: [`DirectoryResolution::resolve`] drops it, so a
//!   distinct refusal spelling here can never become a cross-workspace oracle.
//! * **Revocation.** Removing a member bumps the workspace grant epoch, so a registration minted
//!   under an older epoch is stale. `validate_against` refuses `epoch < query epoch` as
//!   [`DirectoryError::StaleEpoch`]; an equal epoch is current and a greater one is a signed fact
//!   that may raise the pin, the same reading [`crate::PrincipalAssertion`] gives `grant_epoch`.
//!
//! The caller's workspace is never named by the client: on the wire a query carries the workspace
//! the verified principal already established, exactly as the resolve wire carries none. As with
//! [`crate::ServiceUri`], serde re-applies validation on read; a wire value cannot smuggle an
//! unvalidated id, name or epoch past the type. Node identity is the Ed25519 peer id (§9 identity
//! binding): both spellings are shape-checked here, and binding them to the enroll credential is
//! the directory's later pass, not this type's.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::service::ServiceName;

mod responses;

pub use responses::{DirectoryResolution, MAX_DIRECTORY_CANDIDATES};

/// The one directory shape version this build writes and reads.
pub const DIRECTORY_VERSION: u8 = 1;

/// Why a directory value was refused, or a registration did not answer a query. The set is
/// closed: `CrossWorkspace` and `StaleEpoch` name no id, workspace or service back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectoryError {
    /// A version was present but is not [`DIRECTORY_VERSION`].
    UnsupportedVersion,
    /// A member is missing, mistyped, out of bounds, or not a lowercase hex id.
    Malformed,
    /// The registration belongs to another workspace than the query's (§9 isolation).
    CrossWorkspace,
    /// The registration's epoch is below the query's pin: the workspace revoked since (§9
    /// revocation).
    StaleEpoch,
    /// The registration offers another service than the query named.
    ServiceMismatch,
}

impl fmt::Display for DirectoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            DirectoryError::UnsupportedVersion => "unsupported directory version",
            DirectoryError::Malformed => "malformed directory value",
            DirectoryError::CrossWorkspace => "registration is in another workspace",
            DirectoryError::StaleEpoch => "registration epoch is stale",
            DirectoryError::ServiceMismatch => "registration offers another service",
        })
    }
}

impl std::error::Error for DirectoryError {}

/// Exactly `bytes` ASCII characters from `[0-9a-f]`. Uppercase and short forms are both refused.
fn is_lower_hex(value: &str, bytes: usize) -> bool {
    value.len() == bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Read the `v` member of a v1 body: a number that must be [`DIRECTORY_VERSION`]. A missing or
/// mistyped member is malformed; a well-typed but different number is an unsupported version.
fn version(object: &Map<String, Value>) -> Result<u8, DirectoryError> {
    match object.get("v") {
        Some(Value::Number(number)) => match number.as_u64() {
            Some(v) if v == u64::from(DIRECTORY_VERSION) => Ok(DIRECTORY_VERSION),
            _ => Err(DirectoryError::UnsupportedVersion),
        },
        _ => Err(DirectoryError::Malformed),
    }
}

fn hex_member<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    bytes: usize,
) -> Result<&'a str, DirectoryError> {
    match object.get(name) {
        Some(Value::String(text)) if is_lower_hex(text, bytes) => Ok(text),
        _ => Err(DirectoryError::Malformed),
    }
}

fn u64_member(object: &Map<String, Value>, name: &str) -> Result<u64, DirectoryError> {
    object
        .get(name)
        .and_then(Value::as_u64)
        .ok_or(DirectoryError::Malformed)
}

fn service_member(object: &Map<String, Value>, name: &str) -> Result<ServiceName, DirectoryError> {
    match object.get(name) {
        Some(Value::String(text)) => {
            ServiceName::parse(text).map_err(|_| DirectoryError::Malformed)
        }
        _ => Err(DirectoryError::Malformed),
    }
}

/// One directory index entry: `{ "v", "workspace", "node_id", "service", "peer_id", "epoch" }`.
///
/// `workspace` is 32 lowercase hex, `node_id` and `peer_id` are 64 lowercase hex (the node id is
/// the Ed25519 peer id), `service` is a validated [`ServiceName`], and `epoch` is the workspace
/// grant epoch the registration was minted under; epochs start at 1, so 0 is malformed. Every
/// constructor and every read re-applies these rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryRegistration {
    /// The shape's version; [`DIRECTORY_VERSION`] for a validated value.
    pub v: u8,
    /// The workspace this entry belongs to, as 32 lowercase hex characters.
    pub workspace: String,
    /// The offering node's id, as 64 lowercase hex characters.
    pub node_id: String,
    /// The one service this entry offers.
    pub service: ServiceName,
    /// The offering peer's id, as 64 lowercase hex characters.
    pub peer_id: String,
    /// The workspace grant epoch at registration. `<` a query's epoch is stale, `==` is
    /// current, `>` is a signed fact that may raise the pin.
    pub epoch: u64,
}

impl DirectoryRegistration {
    /// Build and validate one entry.
    pub fn new(
        workspace: &str,
        node_id: &str,
        service: ServiceName,
        peer_id: &str,
        epoch: u64,
    ) -> Result<DirectoryRegistration, DirectoryError> {
        if !is_lower_hex(workspace, 32)
            || !is_lower_hex(node_id, 64)
            || !is_lower_hex(peer_id, 64)
            || epoch == 0
        {
            return Err(DirectoryError::Malformed);
        }
        Ok(DirectoryRegistration {
            v: DIRECTORY_VERSION,
            workspace: workspace.to_owned(),
            node_id: node_id.to_owned(),
            service,
            peer_id: peer_id.to_owned(),
            epoch,
        })
    }

    /// Read an entry, re-applying every rule. A missing `v` is not v1; a present but unknown
    /// `v` is refused whole rather than decoded as the fields this build knows.
    pub fn from_value(value: &Value) -> Result<DirectoryRegistration, DirectoryError> {
        let object = value.as_object().ok_or(DirectoryError::Malformed)?;
        let v = version(object)?;
        DirectoryRegistration::new(
            hex_member(object, "workspace", 32)?,
            hex_member(object, "node_id", 64)?,
            service_member(object, "service")?,
            hex_member(object, "peer_id", 64)?,
            u64_member(object, "epoch")?,
        )
        .map(|mut registration| {
            registration.v = v;
            registration
        })
    }

    /// Whether this entry answers `query`: same workspace (§9 isolation), same service, and an
    /// epoch at or above the query's pin (§9 revocation). Checked in that order, so a foreign
    /// entry is refused for its workspace before anything else about it is judged.
    pub fn validate_against(&self, query: &DirectoryQuery) -> Result<(), DirectoryError> {
        if self.workspace != query.workspace {
            return Err(DirectoryError::CrossWorkspace);
        }
        if self.service != query.service {
            return Err(DirectoryError::ServiceMismatch);
        }
        if self.epoch < query.epoch {
            return Err(DirectoryError::StaleEpoch);
        }
        Ok(())
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == DIRECTORY_VERSION
    }
}

impl<'de> Deserialize<'de> for DirectoryRegistration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        DirectoryRegistration::from_value(&value).map_err(serde::de::Error::custom)
    }
}

/// One directory query: `{ "v", "workspace", "service", "epoch" }`.
///
/// The workspace is the verified principal's, never a client's guess, and `epoch` is the pin it
/// answers at: registrations below it have been revoked out from under the caller.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryQuery {
    /// The shape's version; [`DIRECTORY_VERSION`] for a validated value.
    pub v: u8,
    /// The workspace to answer in, as 32 lowercase hex characters.
    pub workspace: String,
    /// The one service named.
    pub service: ServiceName,
    /// The caller's epoch pin; registrations below it are stale.
    pub epoch: u64,
}

impl DirectoryQuery {
    /// Build and validate one query.
    pub fn new(
        workspace: &str,
        service: ServiceName,
        epoch: u64,
    ) -> Result<DirectoryQuery, DirectoryError> {
        if !is_lower_hex(workspace, 32) || epoch == 0 {
            return Err(DirectoryError::Malformed);
        }
        Ok(DirectoryQuery {
            v: DIRECTORY_VERSION,
            workspace: workspace.to_owned(),
            service,
            epoch,
        })
    }

    /// Read a query, re-applying every rule; an unknown `v` is refused whole.
    pub fn from_value(value: &Value) -> Result<DirectoryQuery, DirectoryError> {
        let object = value.as_object().ok_or(DirectoryError::Malformed)?;
        let v = version(object)?;
        DirectoryQuery::new(
            hex_member(object, "workspace", 32)?,
            service_member(object, "service")?,
            u64_member(object, "epoch")?,
        )
        .map(|mut query| {
            query.v = v;
            query
        })
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == DIRECTORY_VERSION
    }
}

impl<'de> Deserialize<'de> for DirectoryQuery {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        DirectoryQuery::from_value(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn workspace(fill: char) -> String {
        fill.to_string().repeat(32)
    }

    fn hex_id(fill: char) -> String {
        fill.to_string().repeat(64)
    }

    fn service() -> ServiceName {
        ServiceName::parse("terminal").expect("valid")
    }

    fn other_service() -> ServiceName {
        ServiceName::parse("browser").expect("valid")
    }

    fn registration(
        workspace_fill: char,
        epoch: u64,
    ) -> Result<DirectoryRegistration, DirectoryError> {
        DirectoryRegistration::new(
            &workspace(workspace_fill),
            &hex_id('1'),
            service(),
            &hex_id('2'),
            epoch,
        )
    }

    fn query(workspace_fill: char, epoch: u64) -> Result<DirectoryQuery, DirectoryError> {
        DirectoryQuery::new(&workspace(workspace_fill), service(), epoch)
    }

    #[test]
    fn registration_round_trips_as_a_versioned_shape() {
        let entry = registration('a', 3).expect("valid");
        let value = serde_json::to_value(&entry).expect("serializes");
        assert_eq!(
            value,
            json!({
                "v": DIRECTORY_VERSION,
                "workspace": workspace('a'),
                "node_id": hex_id('1'),
                "service": "terminal",
                "peer_id": hex_id('2'),
                "epoch": 3,
            })
        );
        assert_eq!(
            serde_json::from_value::<DirectoryRegistration>(value).expect("deserializes"),
            entry
        );
        assert!(entry.understood());
    }

    #[test]
    fn registration_refuses_malformed_ids_and_a_zero_epoch() {
        assert_eq!(
            DirectoryRegistration::new(
                "A".repeat(32).as_str(),
                &hex_id('1'),
                service(),
                &hex_id('2'),
                1,
            ),
            Err(DirectoryError::Malformed),
            "an uppercase workspace is refused"
        );
        assert_eq!(
            DirectoryRegistration::new(
                &workspace('a'),
                "1".repeat(63).as_str(),
                service(),
                &hex_id('2'),
                1,
            ),
            Err(DirectoryError::Malformed),
            "a short node id is refused"
        );
        assert_eq!(
            DirectoryRegistration::new(&workspace('a'), &hex_id('1'), service(), "zz", 1,),
            Err(DirectoryError::Malformed),
            "a non-hex peer id is refused"
        );
        assert_eq!(
            registration('a', 0),
            Err(DirectoryError::Malformed),
            "epoch 0 is malformed: epochs start at 1"
        );
    }

    #[test]
    fn registration_read_refuses_bad_members_and_an_unknown_version() {
        let good = serde_json::to_value(registration('a', 2).expect("valid")).expect("serializes");

        let mut bad_service = good.clone();
        bad_service["service"] = json!("Terminal");
        assert_eq!(
            DirectoryRegistration::from_value(&bad_service),
            Err(DirectoryError::Malformed)
        );

        let mut missing_peer = good.clone();
        missing_peer
            .as_object_mut()
            .expect("object")
            .remove("peer_id");
        assert_eq!(
            DirectoryRegistration::from_value(&missing_peer),
            Err(DirectoryError::Malformed)
        );

        let mut future = good.clone();
        future["v"] = json!(DIRECTORY_VERSION + 1);
        assert_eq!(
            DirectoryRegistration::from_value(&future),
            Err(DirectoryError::UnsupportedVersion),
            "an unknown version is refused whole"
        );

        let mut no_version = good;
        no_version.as_object_mut().expect("object").remove("v");
        assert_eq!(
            DirectoryRegistration::from_value(&no_version),
            Err(DirectoryError::Malformed),
            "a missing version is not v1"
        );
    }

    #[test]
    fn a_registration_answers_only_its_own_workspace() {
        let entry = registration('a', 2).expect("valid");
        assert_eq!(
            entry.validate_against(&query('b', 2).expect("valid")),
            Err(DirectoryError::CrossWorkspace),
            "§9 isolation: another workspace's entry never answers"
        );
        assert_eq!(
            entry.validate_against(&query('a', 2).expect("valid")),
            Ok(()),
            "the same workspace answers"
        );
    }

    #[test]
    fn a_stale_epoch_is_refused_and_a_newer_one_is_current() {
        let entry = registration('a', 2).expect("valid");
        assert_eq!(
            entry.validate_against(&query('a', 3).expect("valid")),
            Err(DirectoryError::StaleEpoch),
            "§9 revocation: below the pin is stale"
        );
        assert_eq!(
            entry.validate_against(&query('a', 2).expect("valid")),
            Ok(()),
            "at the pin is current"
        );
        assert_eq!(
            entry.validate_against(&query('a', 1).expect("valid")),
            Ok(()),
            "above the pin may raise it"
        );
    }

    #[test]
    fn an_entry_for_another_service_does_not_answer() {
        let entry = registration('a', 2).expect("valid");
        let asking = DirectoryQuery::new(&workspace('a'), other_service(), 2).expect("valid");
        assert_eq!(
            entry.validate_against(&asking),
            Err(DirectoryError::ServiceMismatch)
        );
    }

    #[test]
    fn query_round_trips_and_refuses_a_zero_pin() {
        let asking = query('a', 2).expect("valid");
        let value = serde_json::to_value(&asking).expect("serializes");
        assert_eq!(
            value,
            json!({
                "v": DIRECTORY_VERSION,
                "workspace": workspace('a'),
                "service": "terminal",
                "epoch": 2,
            })
        );
        assert_eq!(
            serde_json::from_value::<DirectoryQuery>(value).expect("deserializes"),
            asking
        );
        assert_eq!(
            DirectoryQuery::new(&workspace('a'), service(), 0),
            Err(DirectoryError::Malformed)
        );
    }

    #[test]
    fn directory_error_messages_name_the_problem() {
        assert!(DirectoryError::CrossWorkspace
            .to_string()
            .contains("workspace"));
        assert!(DirectoryError::StaleEpoch.to_string().contains("stale"));
    }
}
