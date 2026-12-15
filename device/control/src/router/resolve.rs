//! The resolve path: one versioned or legacy service spelling -> bounded online holders in one
//! workspace.
//!
//! This is a library seam (P4's router role stays dormant), not a new HTTP door: `/mcp/all` keeps
//! its own resolution and is unchanged. The wire types live in `summrise_protocol::resolve` (P4-1);
//! this module is their first caller and adds no parallel schema. The flags, the route decision and
//! the grant issuance that build on [`resolve`] stay in [`super`].

use serde_json::Value;
use summrise_protocol::{ResolveHolder, ResolveReply, ResolveRequest, ResolveWireError};

/// One in-scope machine the caller may reach, as the registry sees it.
#[derive(Clone, Debug)]
pub struct ResolveDevice {
    /// The device id.
    pub id: String,
    /// Its label in the caller's workspace, when it has one.
    pub name: Option<String>,
}

/// The caller's verified context. None of it comes from the request body.
#[derive(Clone, Debug)]
pub struct ResolveScope<'a> {
    /// The workspace's current grant epoch.
    pub workspace_epoch: u64,
    /// The epoch carried by the caller's verified credential (0 = a pre-epoch caller).
    pub credential_epoch: u64,
    /// The token's allow-list, already narrowed to this workspace.
    pub allowed: &'a [String],
    /// The machines in this workspace, already narrowed by the allow-list.
    pub devices: &'a [ResolveDevice],
}

/// A refusal before any reply is written. Closed set; no variant carries a device or label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveRefusal {
    /// The caller's credential predates a revocation.
    StaleEpoch,
    /// `panel://` at this router; the panel door owns that scheme.
    WrongDoor,
    /// The wire value or its version is not understood.
    Wire(ResolveWireError),
}

impl std::fmt::Display for ResolveRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = match self {
            Self::StaleEpoch => "stale_epoch",
            Self::WrongDoor => "wrong_door",
            Self::Wire(error) => return write!(f, "{error}"),
        };
        f.write_str(code)
    }
}

impl std::error::Error for ResolveRefusal {}

enum Target<'a> {
    /// A v1 `mcp://` ref: service holders only, no device id/name fallback.
    Service,
    /// The legacy bare value: device id, then unique device label, then service.
    Legacy(&'a str),
}

/// Resolve one request against one workspace's holders.
///
/// `holders` must be the online holders of the requested service name in the caller's workspace:
/// the workspace key is the caller's, so a foreign row cannot be named here. The reply's closed
/// resolution set comes from the protocol; out-of-scope, offline and cross-workspace all read as
/// `unknown`, never as a distinct answer (ADR S3).
pub fn resolve(
    request: &ResolveRequest,
    scope: &ResolveScope<'_>,
    holders: &[String],
) -> Result<ResolveReply, ResolveRefusal> {
    // The epoch is the credential's, not a claim the request body could forge or replay.
    if scope.credential_epoch != 0 && scope.credential_epoch != scope.workspace_epoch {
        return Err(ResolveRefusal::StaleEpoch);
    }
    let target = match request {
        ResolveRequest::Legacy(value) => {
            let Value::String(value) = value else {
                return Err(ResolveRefusal::Wire(ResolveWireError::Malformed));
            };
            Target::Legacy(value)
        }
        ResolveRequest::V1(request) => {
            // A future shape is refused whole as a wire error, never as a door decision: the
            // taxonomy keeps a bad `v` distinct from `panel://` at the MCP router.
            if !request.understood() || !request.service.understood() {
                return Err(ResolveRefusal::Wire(ResolveWireError::UnsupportedVersion));
            }
            if request.wrong_door() {
                return Err(ResolveRefusal::WrongDoor);
            }
            Target::Service
        }
    };

    let in_scope = |id: &str| scope.allowed.iter().any(|allowed| allowed == id);
    let service_holders = || {
        holders
            .iter()
            .map(String::as_str)
            .filter(|id| in_scope(id))
            .collect::<Vec<&str>>()
    };
    let candidates: Vec<&str> = match target {
        Target::Service => service_holders(),
        Target::Legacy(value) => {
            if in_scope(value) {
                vec![value]
            } else {
                let labels: Vec<&str> = scope
                    .devices
                    .iter()
                    .filter(|device| device.name.as_deref() == Some(value) && in_scope(&device.id))
                    .map(|device| device.id.as_str())
                    .collect();
                if labels.is_empty() {
                    service_holders()
                } else {
                    labels
                }
            }
        }
    };

    let rows = candidates
        .into_iter()
        .map(|id| {
            let name = scope
                .devices
                .iter()
                .find(|device| device.id == id)
                .and_then(|device| device.name.as_deref());
            ResolveHolder::online(id, name)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(ResolveRefusal::Wire)?;
    match rows.len() {
        0 => Ok(ResolveReply::unknown()),
        1 => {
            let id = rows[0].id.clone();
            ResolveReply::resolved(&id, rows).map_err(ResolveRefusal::Wire)
        }
        _ => ResolveReply::ambiguous(rows).map_err(ResolveRefusal::Wire),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use summrise_protocol::{
        Resolution, ResolveRequest, ResolveRequestV1, ServiceName, ServiceRef, UriScheme,
    };

    use super::{resolve, ResolveDevice, ResolveRefusal, ResolveScope};

    fn device(id: &str, label: Option<&str>) -> ResolveDevice {
        ResolveDevice {
            id: id.to_owned(),
            name: label.map(str::to_owned),
        }
    }

    fn v1(name: &str) -> ResolveRequest {
        let service = ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(name).expect("a service name"),
        );
        ResolveRequest::V1(ResolveRequestV1::new(service))
    }

    fn legacy(value: &str) -> ResolveRequest {
        serde_json::from_value(json!(value)).expect("a bare legacy request")
    }

    #[test]
    fn two_workspaces_with_the_same_name_never_share_holders() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("Desk A")), device(&b, Some("Desk B"))];
        let allowed = [a.clone(), b.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect("one local holder resolves");
        assert_eq!(reply.resolution, Resolution::Resolved);
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
        assert_eq!(reply.holders.len(), 1);
        let rendered = serde_json::to_string(&reply).expect("the reply serializes");
        assert!(!rendered.contains(&b), "the foreign holder is never named");

        let reply = resolve(&v1("files"), &scope, &[]).expect("an unknown name answers");
        assert_eq!(reply.resolution, Resolution::Unknown);
        let rendered = serde_json::to_string(&reply).expect("the reply serializes");
        assert!(!rendered.contains(&b), "no foreign id is disclosed");
    }

    #[test]
    fn a_stale_credential_epoch_is_refused_without_naming_anything() {
        let a = "aa".repeat(32);
        let devices = [device(&a, Some("Desk A"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 2,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let refusal = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect_err("a credential minted before the revocation is stale");
        assert_eq!(refusal, ResolveRefusal::StaleEpoch);
        assert!(!refusal.to_string().contains(&a));
        assert!(!refusal.to_string().contains("files"));

        let scope = ResolveScope {
            credential_epoch: 2,
            ..scope
        };
        let reply = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect("a credential at the live epoch resolves");
        assert_eq!(reply.resolution, Resolution::Resolved);
    }

    #[test]
    fn ambiguity_is_bounded_and_flagged() {
        let allowed: Vec<String> = (0..11).map(|n| format!("{:064x}", n)).collect();
        let devices: Vec<ResolveDevice> =
            allowed.iter().map(|id| device(id, Some("Desk"))).collect();
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, &allowed).expect("an ambiguity is a reply");
        assert_eq!(reply.resolution, Resolution::Ambiguous);
        assert_eq!(reply.holders.len(), 10, "the list is bounded");
        assert!(
            reply.truncated,
            "the eleventh candidate is counted, not named"
        );
    }

    #[test]
    fn the_allow_list_narrows_holders_without_widening_reach() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("Desk A")), device(&b, Some("Desk B"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, &[a.clone(), b.clone()])
            .expect("only the token's holder resolves");
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
    }

    #[test]
    fn a_legacy_bare_value_keeps_id_then_label_then_service_precedence() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("files")), device(&b, Some("Desk B"))];
        let allowed = [a.clone(), b.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&legacy(&a), &scope, &[]).expect("an exact id resolves");
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
        // A device label is arbitrary UTF-8; only the directory read parses a ServiceName.
        let reply = resolve(&legacy("Desk B"), &scope, &[]).expect("a unique label resolves");
        assert_eq!(reply.device.as_deref(), Some(b.as_str()));
        let reply = resolve(&legacy("terminal"), &scope, std::slice::from_ref(&b))
            .expect("the service is consulted last");
        assert_eq!(reply.device.as_deref(), Some(b.as_str()));
    }

    #[test]
    fn a_panel_ref_is_refused_before_any_lookup() {
        let a = "aa".repeat(32);
        let devices = [device(&a, Some("Desk A"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let service = ServiceRef::new(
            UriScheme::Panel,
            ServiceName::parse(&a).expect("a device id is a service name"),
        );
        let request = ResolveRequest::V1(ResolveRequestV1::new(service));
        assert_eq!(
            resolve(&request, &scope, std::slice::from_ref(&a)).expect_err("wrong door"),
            ResolveRefusal::WrongDoor
        );
    }
}
