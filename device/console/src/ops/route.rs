//! The `/ops/*` route table, its path predicate, the rollout mode and the shared hub state.
//!
//! Both registration and the dispatch test read [`OPS_ROUTES`], so a route cannot be registered
//! without a test seeing it (or tested without being real).

use std::sync::Mutex;

use serde::Serialize;

use super::{OpsBuffer, OPS_FLAG};

/// The one route table. Both registration and the dispatch test read this constant, so a route
/// cannot be registered without a test seeing it (or tested without being real).
// The manifest fields are the evidence and the dispatch test's contract; the router reads `path`
// at startup and the other fields are intentionally not needed to build an axum `MethodRouter`.
#[allow(dead_code)]
pub(crate) struct OpsRoute {
    pub(crate) path: &'static str,
    pub(crate) methods: &'static [&'static str],
    pub(crate) handler: &'static str,
    pub(crate) status: &'static str,
}

pub(crate) const OPS_ROUTES: &[OpsRoute] = &[
    OpsRoute {
        path: "/ops/query",
        methods: &["GET"],
        handler: "ops::query",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/events",
        methods: &["GET"],
        handler: "ops::events",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/capability",
        methods: &["POST"],
        handler: "ops::capability",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/heartbeat",
        methods: &["POST"],
        handler: "ops::heartbeat",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/frames",
        methods: &["GET"],
        handler: "ops::frames",
        status: "M1 stub",
    },
    OpsRoute {
        path: "/ops/replay",
        methods: &["GET"],
        handler: "ops::replay",
        status: "M2",
    },
    OpsRoute {
        path: "/ops/frames/pack",
        methods: &["GET"],
        handler: "ops::frames_pack",
        status: "M2",
    },
    OpsRoute {
        path: "/ops/health",
        methods: &["GET"],
        handler: "ops::health",
        status: "M0",
    },
    OpsRoute {
        path: "/ops/takeover",
        methods: &["POST"],
        handler: "ops::takeover",
        status: "O1-L2",
    },
];

/// Whether a path belongs to this namespace. The capability layer uses this before it reads a
/// header, so a legacy path takes exactly the same code path it did before the layer existed.
pub(crate) fn is_ops_path(path: &str) -> bool {
    path == "/ops" || path.starts_with("/ops/")
}

/// `SUMMRISE_OPS_STREAM`: absent, empty and unknown values all mean `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OpsMode {
    Off,
    Local,
    Relay,
}

impl OpsMode {
    pub(crate) fn parse(raw: Option<&str>) -> Self {
        // Literal match, like the device seam: a padded or upper-cased value is malformed and
        // must fail closed, never be normalised into a rollout stage.
        match raw.unwrap_or_default() {
            "local" => OpsMode::Local,
            "relay" => OpsMode::Relay,
            _ => OpsMode::Off,
        }
    }

    pub(crate) fn from_env() -> Self {
        // Reading a non-Unicode value is the same as not configuring the flag: never let a bad
        // environment turn on a new transport.
        Self::parse(std::env::var(OPS_FLAG).ok().as_deref())
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            OpsMode::Off => "off",
            OpsMode::Local => "local",
            OpsMode::Relay => "relay",
        }
    }

    /// At `off` there is no new transport. The route table still exists, so a UI can discover it,
    /// but only `/ops/health` answers facts; the rest say `ops_disabled` explicitly.
    pub(crate) fn streams_enabled(self) -> bool {
        !matches!(self, OpsMode::Off)
    }
}

/// The ops state the console owns: the rollout mode and one bounded event buffer shared by every
/// handler. Kept in `Inner` so a restart forgets it, just like sessions and captures.
pub(crate) struct OpsHub {
    pub(crate) mode: OpsMode,
    pub(crate) buffer: Mutex<OpsBuffer>,
}

impl OpsHub {
    pub(crate) fn new(mode: OpsMode) -> Self {
        Self {
            mode,
            buffer: Mutex::new(OpsBuffer::new()),
        }
    }
}
