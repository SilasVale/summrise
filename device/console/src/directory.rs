//! The service directory: what each device says it offers, bounded and in memory.
//!
//! A device registers its service names when its channel opens; the page resolves a name through
//! this directory instead of guessing from the device list (design §8 A3/A4). The directory is not
//! persisted: a device re-registers on every connect, so a console restart costs one reconnect,
//! not a stale row nobody can retract.
//!
//! Storage is bounded twice - per device and in total - because registration is device-driven:
//! a device that registers in a loop must hit a ceiling, not grow the console's memory without
//! bound. A registration is all-or-nothing: a batch that would pass either ceiling changes
//! nothing, so a caller never sees half of its names registered.
//!
//! A row exists only while it holds at least one name, so the number of device rows is bounded by
//! the total cap as well.

use std::collections::{BTreeMap, BTreeSet};

use summrise_protocol::ServiceName;

use crate::workspace::WorkspaceId;

mod registration;
mod resolution;

/// The in-memory directory: a per-(workspace, device) set of names, and the total it counts to.
///
/// Rows are keyed by the owning workspace as well as the device id, so two workspaces may hold the
/// same device id - or the same service name - without either ever resolving the other's row. A
/// lookup always names its workspace; the directory has no "any workspace" read.
#[derive(Debug, Default)]
pub(crate) struct ServiceDirectory {
    /// Keyed by `(workspace hex, device id)`, the same owner-first key the device registry uses.
    /// Sorted so `list` is deterministic and a lookup is a set probe.
    by_device: BTreeMap<(String, String), BTreeSet<ServiceName>>,
    /// Every registered name, over all devices; kept so the total cap is a constant-time check.
    total: usize,
}

pub(crate) use registration::{DirectoryError, MAX_SERVICES_PER_DEVICE, MAX_SERVICES_TOTAL};
pub(crate) use resolution::D2dResolution;

impl ServiceDirectory {
    /// An empty directory.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The row key for one device in one workspace.
    fn key(workspace: &WorkspaceId, device_id: &str) -> (String, String) {
        (workspace.as_hex(), device_id.to_owned())
    }

    /// The device's copy of `name` in `workspace`, if it registered it.
    pub(crate) fn resolve(
        &self,
        workspace: &WorkspaceId,
        device_id: &str,
        name: &ServiceName,
    ) -> Option<&ServiceName> {
        self.by_device
            .get(&Self::key(workspace, device_id))?
            .get(name)
    }

    /// Every name `device_id` registered in `workspace`, sorted. Empty for an unknown device.
    pub(crate) fn list(&self, workspace: &WorkspaceId, device_id: &str) -> Vec<&ServiceName> {
        self.by_device
            .get(&Self::key(workspace, device_id))
            .map(|held| held.iter().collect())
            .unwrap_or_default()
    }

    /// The devices in `workspace` that registered `name`, sorted.
    ///
    /// This is A4's routing primitive: a service name resolves to device ids inside one workspace
    /// and nowhere else. The caller decides which of them it may reach and whether one is enough.
    pub(crate) fn holders(&self, workspace: &WorkspaceId, name: &ServiceName) -> Vec<&str> {
        let owner = workspace.as_hex();
        let mut holders = Vec::new();
        for (row_workspace, device_id) in self.by_device.keys() {
            // `resolve` is the one per-device answer; a holder is a row it answers for.
            if row_workspace == &owner && self.resolve(workspace, device_id, name).is_some() {
                holders.push(device_id.as_str());
            }
        }
        holders
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::Workspace;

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

    fn labelled<'a>(
        directory: &'a ServiceDirectory,
        workspace: &WorkspaceId,
        device_id: &str,
    ) -> Vec<&'a str> {
        directory
            .list(workspace, device_id)
            .into_iter()
            .map(ServiceName::as_str)
            .collect()
    }

    #[test]
    fn register_then_list_and_resolve() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal", "files"]))
            .expect("under the caps");

        assert_eq!(labelled(&directory, &ws(), "dev1"), ["files", "terminal"]);
        assert_eq!(
            directory
                .resolve(&ws(), "dev1", &name("terminal"))
                .map(ServiceName::as_str),
            Some("terminal")
        );
        assert_eq!(directory.total, 2);
    }

    #[test]
    fn resolve_and_list_are_per_device() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");

        assert_eq!(directory.resolve(&ws(), "dev2", &name("terminal")), None);
        assert!(labelled(&directory, &ws(), "dev2").is_empty());
    }

    #[test]
    fn an_unknown_device_is_empty_not_an_error() {
        let directory = ServiceDirectory::new();

        assert_eq!(directory.resolve(&ws(), "nobody", &name("terminal")), None);
        assert!(labelled(&directory, &ws(), "nobody").is_empty());
        assert_eq!(directory.total, 0);
    }

    #[test]
    fn a_workspace_never_sees_another_workspaces_rows() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");

        // The same device id in another workspace is a different row, and it is empty.
        assert!(labelled(&directory, &other_ws(), "dev1").is_empty());
        assert_eq!(
            directory.resolve(&other_ws(), "dev1", &name("terminal")),
            None
        );
        assert!(directory.holders(&other_ws(), &name("terminal")).is_empty());
        assert!(!directory.remove(&other_ws(), "dev1"), "no foreign row");
        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);

        // Two workspaces may hold the same device id and the same name independently.
        directory
            .register(&other_ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");
        assert_eq!(directory.total, 2, "one name per workspace, counted twice");
        assert!(directory.remove(&other_ws(), "dev1"));
        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);
    }

    #[test]
    fn holders_lists_the_devices_of_one_workspace_only() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev2", &names(&["files", "terminal"]))
            .expect("under the caps");
        directory
            .register(&ws(), "dev1", &names(&["files"]))
            .expect("under the caps");
        directory
            .register(&other_ws(), "dev3", &names(&["files"]))
            .expect("under the caps");

        assert_eq!(
            directory.holders(&ws(), &name("files")),
            ["dev1", "dev2"],
            "sorted, and only this workspace's devices"
        );
        assert_eq!(directory.holders(&ws(), &name("terminal")), ["dev2"]);
        assert_eq!(directory.holders(&other_ws(), &name("files")), ["dev3"]);
        assert!(directory
            .holders(&ws(), &name("nobody-has-this"))
            .is_empty());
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
}
