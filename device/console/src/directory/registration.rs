//! The registration half of the service directory: a device's claim, bounded and
//! all-or-nothing.
//!
//! Split from `directory.rs` so the reads half owns the stored rows and this half owns what
//! may change them: the two caps, the refusal, and the decision between them.

use std::collections::BTreeSet;

use summrise_protocol::ServiceName;

use super::ServiceDirectory;
use crate::workspace::WorkspaceId;

/// The most services one device may register.
pub(crate) const MAX_SERVICES_PER_DEVICE: usize = 64;
/// The most services all devices together may register.
pub(crate) const MAX_SERVICES_TOTAL: usize = 4096;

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

/// Decide whether `new_names` more names fit: the device's own cap first, then the
/// directory's total. A batch that fits both exactly is admitted; no new names always is,
/// so a repeat at a cap stays a no-op rather than an error.
pub(crate) fn check_caps(
    held: usize,
    total: usize,
    new_names: usize,
) -> Result<(), DirectoryError> {
    if held + new_names > MAX_SERVICES_PER_DEVICE {
        return Err(DirectoryError::PerDeviceCap {
            cap: MAX_SERVICES_PER_DEVICE,
        });
    }
    if total + new_names > MAX_SERVICES_TOTAL {
        return Err(DirectoryError::TotalCap {
            cap: MAX_SERVICES_TOTAL,
        });
    }
    Ok(())
}

impl ServiceDirectory {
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
        check_caps(held, self.total, new.len())?;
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
}

#[cfg(test)]
mod tests {
    use super::super::ServiceDirectory;
    use super::*;
    use crate::workspace::{Workspace, WorkspaceId};
    use summrise_protocol::ServiceName;

    fn name(value: &str) -> ServiceName {
        ServiceName::parse(value).expect("test name is valid")
    }

    fn names(values: &[&str]) -> Vec<ServiceName> {
        values.iter().map(|value| name(value)).collect()
    }

    fn ws() -> WorkspaceId {
        Workspace::fixture(1).id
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
    fn duplicate_registration_is_idempotent() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &names(&["terminal", "terminal"]))
            .expect("under the caps");
        directory
            .register(&ws(), "dev1", &names(&["terminal"]))
            .expect("a repeat is not an error");

        assert_eq!(labelled(&directory, &ws(), "dev1"), ["terminal"]);
        assert_eq!(directory.total, 1);

        // The same name on another device is a different registration.
        directory
            .register(&ws(), "dev2", &names(&["terminal"]))
            .expect("under the caps");
        assert_eq!(directory.total, 2);
    }

    #[test]
    fn empty_registration_creates_no_row() {
        let mut directory = ServiceDirectory::new();
        directory
            .register(&ws(), "dev1", &[])
            .expect("nothing to store is not an error");

        assert!(labelled(&directory, &ws(), "dev1").is_empty());
        assert_eq!(directory.total, 0);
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
        assert_eq!(directory.total, MAX_SERVICES_PER_DEVICE);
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
        assert_eq!(directory.total, MAX_SERVICES_TOTAL);

        assert_eq!(
            directory.register(&ws(), "one-more-device", &names(&["terminal"])),
            Err(DirectoryError::TotalCap {
                cap: MAX_SERVICES_TOTAL
            })
        );
        assert_eq!(directory.total, MAX_SERVICES_TOTAL);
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
        assert_eq!(directory.total, 1);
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
        assert_eq!(directory.total, 0);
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
        assert_eq!(directory.total, 1);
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
        assert_eq!(directory.total, 1, "only dev2's name is left");
        assert_eq!(labelled(&directory, &ws(), "dev2"), ["browser"]);
    }

    #[test]
    fn exactly_at_both_caps_is_admitted() {
        assert_eq!(
            check_caps(MAX_SERVICES_PER_DEVICE - 2, MAX_SERVICES_TOTAL - 2, 2),
            Ok(())
        );
    }

    #[test]
    fn one_past_the_per_device_cap_is_refused() {
        assert_eq!(
            check_caps(MAX_SERVICES_PER_DEVICE, 0, 1),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
    }

    #[test]
    fn one_past_the_total_cap_is_refused() {
        assert_eq!(
            check_caps(0, MAX_SERVICES_TOTAL, 1),
            Err(DirectoryError::TotalCap {
                cap: MAX_SERVICES_TOTAL
            })
        );
    }

    #[test]
    fn the_per_device_cap_is_decided_before_the_total_cap() {
        assert_eq!(
            check_caps(MAX_SERVICES_PER_DEVICE, MAX_SERVICES_TOTAL, 1),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
    }

    #[test]
    fn no_new_names_is_admitted_at_both_caps() {
        assert_eq!(
            check_caps(MAX_SERVICES_PER_DEVICE, MAX_SERVICES_TOTAL, 0),
            Ok(())
        );
    }
}
