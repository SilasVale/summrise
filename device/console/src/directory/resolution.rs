//! The admitted-resolution half of the service directory: which holders a peer caller may
//! reach, decided without the directory's storage.
//!
//! Split from `directory.rs` so the registration/reads half owns storage and this half owns
//! the admission decision: `ServiceDirectory::resolve_admitted` looks the holders up and
//! hands them to [`admitted_resolution`], the one place that turns holders plus an admission
//! rule into a `D2dResolution`.

use summrise_protocol::ServiceName;

use super::ServiceDirectory;
use crate::workspace::WorkspaceId;

/// What one node-to-node lookup decided: at most one admitted holder, the count when the
/// admission rule left several, or nothing.
///
/// The set is closed and carries no name an admission rule refused: a holder the caller may not
/// reach and a name nobody registered are the same `Unknown` answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum D2dResolution {
    /// Exactly one admitted holder.
    Resolved(String),
    /// Several admitted holders: a count, never a guess between them.
    Ambiguous(usize),
    /// No admitted holder - also a name only another workspace has.
    Unknown,
}

/// Turn one name's `holders` into the caller's answer under the admission rule `admits`.
///
/// Only admitted holders count: zero is `Unknown` (indistinguishable from a name nobody
/// registered), one is `Resolved`, and several are a count of the admitted, never a guess.
pub(crate) fn admitted_resolution(
    holders: &[&str],
    admits: impl Fn(&str) -> bool,
) -> D2dResolution {
    let admitted: Vec<&str> = holders
        .iter()
        .copied()
        .filter(|device_id| admits(device_id))
        .collect();
    match admitted.len() {
        0 => D2dResolution::Unknown,
        1 => D2dResolution::Resolved(admitted[0].to_owned()),
        count => D2dResolution::Ambiguous(count),
    }
}

impl ServiceDirectory {
    /// Resolve `name` for a peer caller: the target workspace's holders, kept only when `admits`
    /// says the caller may reach that device.
    ///
    /// The workspace key is the target's, so a foreign row is never a candidate; an unadmitted
    /// holder is indistinguishable from an unknown name. The admission rule is the workspace's
    /// one decision (profile, service ACL, share), passed in so the directory stays a lookup.
    pub(crate) fn resolve_admitted<F>(
        &self,
        target: &WorkspaceId,
        name: &ServiceName,
        admits: F,
    ) -> D2dResolution
    where
        F: Fn(&str) -> bool,
    {
        let holders = self.holders(target, name);
        admitted_resolution(&holders, admits)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ServiceDirectory;
    use super::{admitted_resolution, D2dResolution};
    use crate::workspace::{Workspace, WorkspaceId};
    use summrise_protocol::ServiceName;

    fn name(value: &str) -> ServiceName {
        ServiceName::parse(value).expect("test name is valid")
    }

    fn names(values: &[&str]) -> Vec<ServiceName> {
        values.iter().map(|value| name(value)).collect()
    }

    /// Two deterministic, distinct workspaces; the directory never mixes them.
    fn ws() -> WorkspaceId {
        Workspace::fixture(1).id
    }

    fn other_ws() -> WorkspaceId {
        Workspace::fixture(2).id
    }

    /// One node-to-node answer: the directory finds the workspace's holders and the admission
    /// rule (the workspace's own decision) keeps at most the ones a caller may reach. Nothing
    /// unadmitted is ever returned - a no-share answer is the same empty answer as an unknown
    /// name, never a distinct "it exists but you may not".
    #[test]
    fn only_an_admitted_holder_resolves_and_an_unadmitted_one_stays_unknown() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev-b", &names(&["files.read"]))
            .expect("under the caps");
        directory
            .register(&ws(), "dev-c", &names(&["files.read"]))
            .expect("under the caps");

        // No admission rule: the holders exist but none is reachable.
        assert_eq!(
            directory.resolve_admitted(&ws(), &name("files.read"), |_| false),
            D2dResolution::Unknown
        );
        // Exactly one admitted: that one, and never the other.
        assert_eq!(
            directory.resolve_admitted(&ws(), &name("files.read"), |id| id == "dev-c"),
            D2dResolution::Resolved("dev-c".to_owned())
        );
        // Both admitted: a count, never a guess between them.
        assert_eq!(
            directory.resolve_admitted(&ws(), &name("files.read"), |_| true),
            D2dResolution::Ambiguous(2)
        );
        // A name registered only in another workspace is not a candidate here at all.
        assert_eq!(
            directory.resolve_admitted(&other_ws(), &name("files.read"), |_| true),
            D2dResolution::Unknown,
            "another workspace's rows are never this target's holders"
        );
    }

    #[test]
    fn no_holders_is_unknown() {
        assert_eq!(admitted_resolution(&[], |_| true), D2dResolution::Unknown);
    }

    #[test]
    fn a_holder_nobody_admits_is_unknown() {
        assert_eq!(
            admitted_resolution(&["dev1", "dev2"], |_| false),
            D2dResolution::Unknown
        );
    }

    #[test]
    fn exactly_one_admitted_holder_resolves() {
        assert_eq!(
            admitted_resolution(&["dev1", "dev2", "dev3"], |id| id == "dev2"),
            D2dResolution::Resolved("dev2".to_owned())
        );
    }

    #[test]
    fn several_admitted_holders_are_a_count_of_the_admitted_only() {
        assert_eq!(
            admitted_resolution(&["dev1", "dev2", "dev3"], |id| id != "dev2"),
            D2dResolution::Ambiguous(2)
        );
    }
}
