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

/// The most services one device may register.
pub(crate) const MAX_SERVICES_PER_DEVICE: usize = 64;
/// The most services all devices together may register.
pub(crate) const MAX_SERVICES_TOTAL: usize = 4096;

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

/// Why a registration was refused. Nothing was stored when one is returned.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DirectoryError {
    /// The device already holds [`MAX_SERVICES_PER_DEVICE`] services.
    PerDeviceCap {
        /// The per-device ceiling that was hit.
        cap: usize,
    },
    /// The directory already holds [`MAX_SERVICES_TOTAL`] services.
    TotalCap {
        /// The total ceiling that was hit.
        cap: usize,
    },
}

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

impl ServiceDirectory {
    /// An empty directory.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The row key for one device in one workspace.
    fn key(workspace: &WorkspaceId, device_id: &str) -> (String, String) {
        (workspace.as_hex(), device_id.to_owned())
    }

    /// Register `names` for `device_id` in `workspace`.
    ///
    /// A name the device already has is a no-op, not an error, so a reconnect that repeats the
    /// same set is harmless. Either every new name is stored or none is.
    pub(crate) fn register(
        &mut self,
        workspace: &WorkspaceId,
        device_id: &str,
        names: &[ServiceName],
    ) -> Result<(), DirectoryError> {
        let key = Self::key(workspace, device_id);
        // Dedupe against the device's set *and* within the batch before deciding the caps.
        let new: BTreeSet<&ServiceName> = names
            .iter()
            .filter(|name| {
                self.by_device
                    .get(&key)
                    .is_none_or(|held| !held.contains(*name))
            })
            .collect();
        let held = self.by_device.get(&key).map_or(0, BTreeSet::len);
        if held + new.len() > MAX_SERVICES_PER_DEVICE {
            return Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE,
            });
        }
        if self.total + new.len() > MAX_SERVICES_TOTAL {
            return Err(DirectoryError::TotalCap {
                cap: MAX_SERVICES_TOTAL,
            });
        }
        if !new.is_empty() {
            let held_names = self.by_device.entry(key).or_default();
            for name in &new {
                held_names.insert((*name).clone());
            }
            self.total += new.len();
        }
        Ok(())
    }

    /// Make `names` the device's whole claim: the previous set is replaced, not extended.
    ///
    /// A registration is what the device says it offers now, so a reconnect that offers less must
    /// not keep the old names alive. The swap is atomic like [`Self::register`]: a batch the caps
    /// refuse leaves the previous set exactly as it was.
    pub(crate) fn replace(
        &mut self,
        workspace: &WorkspaceId,
        device_id: &str,
        names: &[ServiceName],
    ) -> Result<(), DirectoryError> {
        let previous: Vec<ServiceName> = self
            .list(workspace, device_id)
            .into_iter()
            .cloned()
            .collect();
        self.remove(workspace, device_id);
        match self.register(workspace, device_id, names) {
            Ok(()) => Ok(()),
            Err(error) => {
                // The previous set was stored a moment ago, so it fits a directory that just
                // freed it: restoring it cannot fail, and a refused batch changes nothing.
                self.register(workspace, device_id, &previous)
                    .expect("the previous set fit before it was removed");
                Err(error)
            }
        }
    }

    /// Forget every name registered for `device_id` in `workspace`; returns whether a row existed.
    pub(crate) fn remove(&mut self, workspace: &WorkspaceId, device_id: &str) -> bool {
        match self.by_device.remove(&Self::key(workspace, device_id)) {
            Some(held) => {
                self.total -= held.len();
                true
            }
            None => false,
        }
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
        let admitted: Vec<&str> = self
            .holders(target, name)
            .into_iter()
            .filter(|device_id| admits(device_id))
            .collect();
        match admitted.len() {
            0 => D2dResolution::Unknown,
            1 => D2dResolution::Resolved(admitted[0].to_owned()),
            count => D2dResolution::Ambiguous(count),
        }
    }

    /// How many names are registered over all devices.
    #[allow(dead_code)] // The directory's own count; the fleet read lists per device instead.
    pub(crate) fn total(&self) -> usize {
        self.total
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
        assert_eq!(directory.total(), 2);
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
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn duplicate_registration_is_idempotent() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal", "terminal"]))
            .expect("under the caps");
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("a repeat is not an error");

        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);

        // The same name on another device is a different registration.
        directory
            .register(&ws(), "dev2", &names(&["terminal"]))
            .expect("under the caps");
        assert_eq!(directory.total(), 2);
    }

    #[test]
    fn empty_registration_creates_no_row() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &[])
            .expect("nothing to store is not an error");

        assert!(labelled(&directory, &ws(), "dev1").is_empty());
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn per_device_cap_is_enforced_atomically() {
        let mut directory = ServiceDirectory::new();
        let full: Vec<ServiceName> = (0..MAX_SERVICES_PER_DEVICE)
            .map(|index| name(&format!("svc-{index:02}")))
            .collect();
        directory
            .register(&ws(), "dev1", &full)
            .expect("exactly the cap fits");
        assert_eq!(directory.list(&ws(), "dev1").len(), MAX_SERVICES_PER_DEVICE);

        // A device at the cap may repeat what it has...
        directory
            .register(&ws(), "dev1", &names(&["svc-00"]))
            .expect("a repeat is not a new name");
        // ...but one more name is refused, and the batch leaves no trace.
        assert_eq!(
            directory.register(&ws(), "dev1", &names(&["svc-00", "one-more"])),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
        assert_eq!(directory.list(&ws(), "dev1").len(), MAX_SERVICES_PER_DEVICE);
        assert_eq!(directory.resolve(&ws(), "dev1", &name("one-more")), None);
        assert_eq!(directory.total(), MAX_SERVICES_PER_DEVICE);
    }

    #[test]
    fn total_cap_is_enforced_across_devices() {
        let mut directory = ServiceDirectory::new();
        let per_device = MAX_SERVICES_TOTAL / MAX_SERVICES_PER_DEVICE;
        for device in 0..per_device {
            let batch: Vec<ServiceName> = (0..MAX_SERVICES_PER_DEVICE)
                .map(|index| name(&format!("d{device:02}-svc-{index:02}")))
                .collect();
            directory
                .register(&ws(), &format!("dev{device:02}"), &batch)
                .expect("the directory fills to the total cap");
        }
        assert_eq!(directory.total(), MAX_SERVICES_TOTAL);

        assert_eq!(
            directory.register(&ws(), "one-more-device", &names(&["terminal"])),
            Err(DirectoryError::TotalCap {
                cap: MAX_SERVICES_TOTAL
            })
        );
        assert_eq!(directory.total(), MAX_SERVICES_TOTAL);
        assert_eq!(
            directory.resolve(&ws(), "one-more-device", &name("terminal")),
            None
        );
    }

    #[test]
    fn replace_is_the_whole_claim_not_an_extension() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal", "files"]))
            .expect("under the caps");

        directory
            .replace(&ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");

        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);
        assert_eq!(directory.resolve(&ws(), "dev1", &name("files")), None);
    }

    #[test]
    fn replace_with_nothing_removes_the_row() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");

        directory
            .replace(&ws(), "dev1", &[])
            .expect("nothing to store is not an error");

        assert!(labelled(&directory, &ws(), "dev1").is_empty());
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn a_refused_replace_keeps_the_previous_set() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("under the caps");
        let too_many: Vec<ServiceName> = (0..=MAX_SERVICES_PER_DEVICE)
            .map(|index| name(&format!("svc-{index:02}")))
            .collect();

        assert_eq!(
            directory.replace(&ws(), "dev1", &too_many),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);
    }

    #[test]
    fn remove_forgets_the_row_and_its_names() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal", "files"]))
            .expect("under the caps");
        directory
            .register(&ws(), "dev2", &names(&["browser"]))
            .expect("under the caps");

        assert!(directory.remove(&ws(), "dev1"));
        assert!(
            !directory.remove(&ws(), "dev1"),
            "a second remove finds nothing"
        );

        assert!(labelled(&directory, &ws(), "dev1").is_empty());
        assert_eq!(directory.resolve(&ws(), "dev1", &name("terminal")), None);
        assert_eq!(directory.total(), 1, "only dev2's name is left");
        assert_eq!(labelled(&directory, &ws(), "dev2"), ["browser"]);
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
        assert_eq!(
            directory.total(),
            2,
            "one name per workspace, counted twice"
        );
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
