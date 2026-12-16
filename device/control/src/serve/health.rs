//! The control-owned half of the hub entry's `/health`: the device count, the online count
//! from the presence seam and the feature stamps the page reads. Role/scope/version/uptime are
//! the hub-role listener's and are not here; no id, name, key, workspace or secret ever is.
//! The hub entry attaches self presence, so its own registered row is the one online device;
//! remote rows stay offline until remote presence is wired.

use serde::Serialize;

use super::state::ControlState;

/// The control-owned health facts the hub entry composes into its `/health` answer.
///
/// `devices` is the hosted workspace's registered device count (0 when no control role is
/// open); `online` is the number of those devices the presence seam reports online (the hub
/// entry's self presence reports its own row; every other device stays at the closed default);
/// `control_pending`/`control_stuck` stay 0 until a delivery ledger exists; a fact the hub does
/// not actually answer is never reported as served.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HealthFacts {
    pub status: &'static str,
    /// Registered devices in the hosted workspace.
    pub devices: usize,
    /// Devices whose presence is live right now (the hub entry reports its own row; an unopened
    /// hub or a closed presence seam reports 0).
    pub online: usize,
    /// Owed epoch facts (0 until a delivery ledger is wired).
    pub control_pending: usize,
    /// Owed facts past the 60 s gate (0 until a delivery ledger is wired).
    pub control_stuck: usize,
    /// What the page may rely on, as versioned capability numbers.
    pub features: HealthFeatures,
}

/// The capability stamps the hub entry advertises. Additive: absence means the hub predates a
/// member, and a page takes its older path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HealthFeatures {
    /// `1` = `/principal/assertion` is mounted (always mounted at the hub entry).
    pub assertion: u32,
    /// `1` = an aggregate `device` argument accepts `mcp://<service>` and resolves it.
    pub service_uri: u32,
    /// `1` = an `mcp://<service>` argument resolves through the directory/router.
    pub resolve: u32,
    /// `1` = the mesh route can be issued (the hub mints a signed route for a target).
    pub data_plane: u32,
    /// `1` only when a presence source actually answers applied-epoch facts; `0` in M3b. Self
    /// presence answers online facts, not applied-epoch facts, so this stays `0`.
    pub presence_view: u32,
    /// `1` only when a delivery ledger actually acknowledges epochs; `0` in M3b.
    pub control_ack: u32,
}

impl HealthFacts {
    /// The facts for a hub entry with no control role open: zero counts and zero feature
    /// stamps. The hub never advertises a capability it does not serve.
    pub fn absent() -> Self {
        HealthFacts {
            status: "ok",
            devices: 0,
            online: 0,
            control_pending: 0,
            control_stuck: 0,
            features: HealthFeatures {
                assertion: 0,
                service_uri: 0,
                resolve: 0,
                data_plane: 0,
                presence_view: 0,
                control_ack: 0,
            },
        }
    }
}

/// The control facts for one open control state.
pub fn health_facts(state: &ControlState) -> HealthFacts {
    let workspace = state.workspace_id();
    let devices: Vec<crate::devices::Device> = state
        .role()
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .list_for(&workspace);
    let online = devices
        .iter()
        .filter(|device| state.presence().is_online(&workspace, &device.id))
        .count();
    HealthFacts {
        status: "ok",
        devices: devices.len(),
        online,
        control_pending: 0,
        control_stuck: 0,
        features: HealthFeatures {
            assertion: 1,
            service_uri: 1,
            resolve: 1,
            data_plane: 1,
            presence_view: 0,
            control_ack: 0,
        },
    }
}

/// The control facts for an optional control state: `None` answers [`HealthFacts::absent`].
pub fn facts(state: Option<&ControlState>) -> HealthFacts {
    state.map_or_else(HealthFacts::absent, health_facts)
}
