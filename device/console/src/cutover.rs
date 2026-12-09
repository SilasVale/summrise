//! The staged data-plane cutover (P6-D1).
//!
//! P6-D1 moves node-to-node calls from the console relay to the mesh route. The move is staged, not
//! a switch: this module names the stage, decides which plane one call takes, and keeps the
//! rollback one value away.
//!
//! The stage is [`CUTOVER_FLAG`]:
//!
//! - unset or `legacy` (the rollback): the console relay carries every frame, exactly as today;
//! - `shadow`: the relay still answers, and a route, when one can be issued, is observed beside it;
//! - `cutover`: a call with an issuable route takes the mesh, and one without still takes the
//!   relay - so one call can always fall back without a restart.
//!
//! A stage never authorizes anything. A route is a routing fact: the callee still makes the one
//! authorization decision and writes the one audit row. Only the exact lowercase words parse;
//! `1`, `true`, `on`, `LEGACY` and a padded value are refused rather than guessed, because a typo
//! must not silently pick a plane.

use std::ffi::OsStr;

/// The environment variable that names the cutover stage.
pub const CUTOVER_FLAG: &str = "SUMMRISE_P6_CUTOVER";

/// The value that rolls the data plane back: unset or `legacy` is today's console relay.
pub const ROLLBACK_STAGE: &str = "legacy";

/// Whether this build can issue a mesh route.
///
/// P5-2 owns the issuer; until it lands this is false, so a `cutover` stage is reported but never
/// served and every call stays on the relay. It is the one place the flip is made.
pub const ROUTE_ISSUER_AVAILABLE: bool = false;

/// The requested data-plane stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The console relay carries every call. The default, and the rollback.
    Legacy,
    /// The relay answers; a route, when one can be issued, is observed beside it.
    Shadow,
    /// A route when one can be issued; the relay otherwise, per call.
    Cutover,
}

/// Which plane one node-to-node call travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataPlane {
    /// The console forwards the frame, as today.
    ConsoleRelay,
    /// The caller dials the callee with an issued route.
    MeshRoute,
}

/// Why the stage could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutoverError {
    /// The value is not one of the three exact stage names.
    UnknownStage,
}

impl std::fmt::Display for CutoverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownStage => write!(
                f,
                "{CUTOVER_FLAG} must be `legacy`, `shadow` or `cutover` (unset is `legacy`)"
            ),
        }
    }
}

impl std::error::Error for CutoverError {}

impl Stage {
    /// Read the stage: unset is [`Stage::Legacy`], the three exact lowercase words parse, and
    /// anything else is an error rather than a guess.
    pub fn parse(value: Option<&OsStr>) -> Result<Stage, CutoverError> {
        match value {
            None => Ok(Stage::Legacy),
            Some(value) if value == OsStr::new("legacy") => Ok(Stage::Legacy),
            Some(value) if value == OsStr::new("shadow") => Ok(Stage::Shadow),
            Some(value) if value == OsStr::new("cutover") => Ok(Stage::Cutover),
            Some(_) => Err(CutoverError::UnknownStage),
        }
    }

    /// The stage from this process's environment.
    pub fn from_env() -> Result<Stage, CutoverError> {
        Stage::parse(std::env::var_os(CUTOVER_FLAG).as_deref())
    }

    /// The exact word the flag carries.
    pub fn name(self) -> &'static str {
        match self {
            Stage::Legacy => "legacy",
            Stage::Shadow => "shadow",
            Stage::Cutover => "cutover",
        }
    }

    /// The number `GET /health` reports as `features.cutover`: 0 legacy, 1 shadow, 2 cutover.
    pub fn version(self) -> u32 {
        match self {
            Stage::Legacy => 0,
            Stage::Shadow => 1,
            Stage::Cutover => 2,
        }
    }

    /// Which plane a call takes, given whether a route can be issued for it.
    ///
    /// Shadow never serves the route: it is an observation beside the relay answer. Cutover
    /// serves it only when one exists, and falls back to the relay otherwise - the per-call
    /// rollback that makes a bad route one call's problem, not a restart's.
    pub fn data_plane(self, route_available: bool) -> DataPlane {
        match self {
            Stage::Legacy | Stage::Shadow => DataPlane::ConsoleRelay,
            Stage::Cutover if route_available => DataPlane::MeshRoute,
            Stage::Cutover => DataPlane::ConsoleRelay,
        }
    }

    /// Whether the route is observed beside the relay answer rather than used.
    pub fn shadows(self) -> bool {
        self == Stage::Shadow
    }

    /// Whether this stage is the rollback.
    pub fn is_rollback(self) -> bool {
        self == Stage::Legacy
    }
}

impl DataPlane {
    /// The name the startup line and the runbook use.
    pub fn name(self) -> &'static str {
        match self {
            DataPlane::ConsoleRelay => "console_relay",
            DataPlane::MeshRoute => "mesh_route",
        }
    }

    /// The number `GET /health` reports as `features.data_plane`: 0 relay, 1 mesh route.
    pub fn version(self) -> u32 {
        match self {
            DataPlane::ConsoleRelay => 0,
            DataPlane::MeshRoute => 1,
        }
    }
}

/// The stage `GET /health` reports: the flag's value, or the rollback when it is unreadable.
///
/// Startup refuses an unknown value, so this only matters for a test or a health probe of a
/// process that never ran the startup path. Answering the rollback is never a promotion.
pub fn reported_stage() -> Stage {
    Stage::from_env().unwrap_or(Stage::Legacy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn an_unset_flag_is_the_legacy_console_relay() {
        assert_eq!(Stage::parse(None), Ok(Stage::Legacy));
        assert_eq!(Stage::Legacy.name(), "legacy");
        assert_eq!(Stage::Legacy.data_plane(true), DataPlane::ConsoleRelay);
    }

    #[test]
    fn the_three_stages_parse_exactly_and_nothing_else_does() {
        assert_eq!(Stage::parse(Some(OsStr::new("legacy"))), Ok(Stage::Legacy));
        assert_eq!(Stage::parse(Some(OsStr::new("shadow"))), Ok(Stage::Shadow));
        assert_eq!(
            Stage::parse(Some(OsStr::new("cutover"))),
            Ok(Stage::Cutover)
        );
        for wrong in [
            "", "0", "1", "true", "on", "LEGACY", "Legacy", " legacy", "legacy ", "cut",
        ] {
            assert_eq!(
                Stage::parse(Some(OsStr::new(wrong))),
                Err(CutoverError::UnknownStage),
                "{wrong:?} must be refused, never guessed"
            );
        }
    }

    #[test]
    fn a_stage_never_serves_the_relay_from_a_route() {
        // The route is a routing fact: it may move a call, never authorize one.
        assert_eq!(Stage::Legacy.data_plane(true), DataPlane::ConsoleRelay);
        assert_eq!(Stage::Legacy.data_plane(false), DataPlane::ConsoleRelay);
    }

    #[test]
    fn shadow_answers_from_the_relay_and_only_observes() {
        assert!(Stage::Shadow.shadows());
        assert_eq!(Stage::Shadow.data_plane(true), DataPlane::ConsoleRelay);
        assert_eq!(Stage::Shadow.data_plane(false), DataPlane::ConsoleRelay);
        assert!(!Stage::Legacy.shadows());
        assert!(!Stage::Cutover.shadows());
    }

    #[test]
    fn cutover_takes_the_route_only_when_one_can_be_issued() {
        assert_eq!(Stage::Cutover.data_plane(true), DataPlane::MeshRoute);
        assert_eq!(DataPlane::MeshRoute.name(), "mesh_route");
        assert_eq!(DataPlane::ConsoleRelay.name(), "console_relay");
    }

    #[test]
    fn a_cutover_without_a_route_falls_back_to_the_relay_not_a_refusal() {
        // The per-call rollback: one call that cannot route is one call on the legacy plane.
        assert_eq!(Stage::Cutover.data_plane(false), DataPlane::ConsoleRelay);
    }

    #[test]
    fn the_rollback_value_is_legacy_and_reports_todays_plane() {
        assert_eq!(ROLLBACK_STAGE, "legacy");
        assert!(Stage::Legacy.is_rollback());
        assert!(!Stage::Shadow.is_rollback());
        assert!(!Stage::Cutover.is_rollback());
        let rollback = Stage::parse(Some(OsStr::new(ROLLBACK_STAGE))).expect("the rollback parses");
        assert_eq!(rollback.data_plane(true), DataPlane::ConsoleRelay);
    }

    #[test]
    fn the_flag_is_the_one_the_runbook_names() {
        assert_eq!(CUTOVER_FLAG, "SUMMRISE_P6_CUTOVER");
    }

    #[test]
    fn this_build_cannot_issue_a_route_yet() {
        // P5-2 owns the issuer. Until it lands, a cutover stage is reported but never served:
        // the flag is staged, the plane stays the relay. Asserting the outcome (not the constant)
        // keeps this honest and clippy-clean; it fails the day the flip point becomes true and
        // the cutover starts serving the mesh, which is when this test must be rewritten.
        assert_eq!(
            Stage::Cutover.data_plane(ROUTE_ISSUER_AVAILABLE),
            DataPlane::ConsoleRelay
        );
    }
}
