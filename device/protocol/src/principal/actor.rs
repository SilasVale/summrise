//! Who a principal is and what it may do there: the role, the policy that bounds it, and the
//! audience it is addressed to - each a closed set with its own wire spelling.
//!
//! Split from `principal.rs` (fourth cut). `super::*` brings the parent imports and the
//! wire vocabulary.

use super::*;

/// Who a principal is in one workspace. The set is closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A workspace member: cannot call services at a device.
    Member,
    /// An operator: may call the services the workspace granted.
    Operator,
    /// An administrator: the operator's calls plus the admin doors.
    Admin,
}

impl Role {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Member => "member",
            Role::Operator => "operator",
            Role::Admin => "admin",
        }
    }

    /// Parse the closed v1 set; every other string is malformed, never a new role.
    pub fn parse(value: &str) -> Result<Role, PrincipalWireError> {
        match value {
            "member" => Ok(Role::Member),
            "operator" => Ok(Role::Operator),
            "admin" => Ok(Role::Admin),
            _ => Err(PrincipalWireError::Malformed),
        }
    }
}

impl Serialize for Role {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Role::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// The workspace's policy as the assertion carries it. It can only restrict, never widen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// The workspace's ordinary policy.
    Open,
    /// Strict: a workspace-wide audience is refused at a device; only a per-device one is minted.
    Strict,
}

impl Policy {
    /// The v1 spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Policy::Open => "open",
            Policy::Strict => "strict",
        }
    }

    /// Parse the closed v1 set.
    pub fn parse(value: &str) -> Result<Policy, PrincipalWireError> {
        match value {
            "open" => Ok(Policy::Open),
            "strict" => Ok(Policy::Strict),
            _ => Err(PrincipalWireError::Malformed),
        }
    }
}

impl Serialize for Policy {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Policy {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Policy::parse(&value).map_err(serde::de::Error::custom)
    }
}

/// Who an assertion is for: the whole workspace, one device, or one named service.
///
/// The grammar is closed: `workspace`, `device:<64 lowercase hex>`, or `service:<service name>`.
/// An unknown form is refused rather than read as the nearest one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audience {
    /// Any door in the workspace, subject to the workspace policy.
    Workspace,
    /// One device, by its 64-hex id.
    Device(String),
    /// One named service.
    Service(ServiceName),
}

impl Audience {
    /// Parse the closed v1 grammar.
    pub fn parse(value: &str) -> Result<Audience, PrincipalWireError> {
        if value == "workspace" {
            return Ok(Audience::Workspace);
        }
        if let Some(device) = value.strip_prefix("device:") {
            return if is_lower_hex(device, 64) {
                Ok(Audience::Device(device.to_owned()))
            } else {
                Err(PrincipalWireError::Malformed)
            };
        }
        if let Some(service) = value.strip_prefix("service:") {
            return ServiceName::parse(service)
                .map(Audience::Service)
                .map_err(|_| PrincipalWireError::Malformed);
        }
        Err(PrincipalWireError::Malformed)
    }

    /// The v1 spelling, as the canonical message writes it.
    pub fn as_str(&self) -> String {
        match self {
            Audience::Workspace => "workspace".to_owned(),
            Audience::Device(device) => format!("device:{device}"),
            Audience::Service(service) => format!("service:{}", service.as_str()),
        }
    }
}

impl Serialize for Audience {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_str())
    }
}

impl<'de> Deserialize<'de> for Audience {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Audience::parse(&value).map_err(serde::de::Error::custom)
    }
}
