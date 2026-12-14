//! The reads half of the service directory: what a lookup may see, and nothing it may not.
//!
//! Split from `directory.rs` so the storage half owns the rows and this half owns the
//! answers: the per-device resolve/list probes and `holders`, A4's routing primitive.

use summrise_protocol::ServiceName;

use super::ServiceDirectory;
use crate::workspace::WorkspaceId;

/// The device ids among `rows` that hold a name for `owner`.
///
/// A row is a holder only in its own workspace and only while it holds at least one name;
/// a foreign row is dropped rather than answered empty, so a caller never learns another
/// workspace's device ids. Rows arrive in the directory's key order, so the answer is
/// sorted by device id without a sort of its own - the decision is pure, and tested
/// without a directory.
pub(crate) fn holder_ids<'a>(
    rows: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
    owner: &str,
) -> Vec<&'a str> {
    rows.into_iter()
        .filter(|(row_workspace, _, holds)| *row_workspace == owner && *holds)
        .map(|(_, device_id, _)| device_id)
        .collect()
}

impl ServiceDirectory {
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
        let rows = self.by_device.keys().map(|(row_workspace, device_id)| {
            // `resolve` is the one per-device answer; a holder is a row it answers for.
            (
                row_workspace.as_str(),
                device_id.as_str(),
                self.resolve(workspace, device_id, name).is_some(),
            )
        });
        holder_ids(rows, &owner)
    }
}

#[cfg(test)]
mod tests {
    use super::super::ServiceDirectory;
    use super::holder_ids;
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
    fn rows_in_the_owner_workspace_that_hold_are_kept_in_order() {
        let rows = [
            ("ws1", "dev2", true),
            ("ws1", "dev1", true),
            ("ws1", "dev3", false),
        ];
        assert_eq!(holder_ids(rows, "ws1"), ["dev2", "dev1"]);
    }

    #[test]
    fn a_foreign_row_is_never_a_holder() {
        let rows = [("ws2", "dev9", true), ("ws1", "dev1", true)];
        assert_eq!(holder_ids(rows, "ws1"), ["dev1"]);
    }

    #[test]
    fn a_row_that_does_not_hold_is_not_a_holder() {
        let rows = [("ws1", "dev1", false), ("ws2", "dev2", false)];
        assert!(holder_ids(rows, "ws1").is_empty());
    }

    #[test]
    fn no_rows_is_no_holders() {
        assert!(holder_ids([], "ws1").is_empty());
    }
}
