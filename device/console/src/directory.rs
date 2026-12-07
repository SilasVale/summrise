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

/// The most services one device may register.
pub(crate) const MAX_SERVICES_PER_DEVICE: usize = 64;
/// The most services all devices together may register.
pub(crate) const MAX_SERVICES_TOTAL: usize = 4096;

/// The in-memory directory: a per-device set of names, and the total it counts to.
#[derive(Debug, Default)]
pub(crate) struct ServiceDirectory {
    /// Sorted so `list` is deterministic and a lookup is a set probe.
    by_device: BTreeMap<String, BTreeSet<ServiceName>>,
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

impl ServiceDirectory {
    /// An empty directory.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Register `names` for `device_id`.
    ///
    /// A name the device already has is a no-op, not an error, so a reconnect that repeats the
    /// same set is harmless. Either every new name is stored or none is.
    pub(crate) fn register(
        &mut self,
        device_id: &str,
        names: &[ServiceName],
    ) -> Result<(), DirectoryError> {
        // Dedupe against the device's set *and* within the batch before deciding the caps.
        let new: BTreeSet<&ServiceName> = names
            .iter()
            .filter(|name| {
                self.by_device
                    .get(device_id)
                    .is_none_or(|held| !held.contains(*name))
            })
            .collect();
        let held = self.by_device.get(device_id).map_or(0, BTreeSet::len);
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
            let held_names = self.by_device.entry(device_id.to_owned()).or_default();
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
        device_id: &str,
        names: &[ServiceName],
    ) -> Result<(), DirectoryError> {
        let previous: Vec<ServiceName> = self.list(device_id).into_iter().cloned().collect();
        self.remove(device_id);
        match self.register(device_id, names) {
            Ok(()) => Ok(()),
            Err(error) => {
                // The previous set was stored a moment ago, so it fits a directory that just
                // freed it: restoring it cannot fail, and a refused batch changes nothing.
                self.register(device_id, &previous)
                    .expect("the previous set fit before it was removed");
                Err(error)
            }
        }
    }

    /// Forget every name registered for `device_id`; returns whether a row existed.
    pub(crate) fn remove(&mut self, device_id: &str) -> bool {
        match self.by_device.remove(device_id) {
            Some(held) => {
                self.total -= held.len();
                true
            }
            None => false,
        }
    }

    /// The device's copy of `name`, if it registered it.
    #[allow(dead_code)] // A4 routing resolves through this; no caller in this slice yet.
    pub(crate) fn resolve(&self, device_id: &str, name: &ServiceName) -> Option<&ServiceName> {
        self.by_device.get(device_id)?.get(name)
    }

    /// Every name the device registered, sorted. Empty for an unknown device.
    pub(crate) fn list(&self, device_id: &str) -> Vec<&ServiceName> {
        self.by_device
            .get(device_id)
            .map(|held| held.iter().collect())
            .unwrap_or_default()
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

    fn name(value: &str) -> ServiceName {
        ServiceName::parse(value).expect("test name is valid")
    }

    fn names(values: &[&str]) -> Vec<ServiceName> {
        values.iter().map(|value| name(value)).collect()
    }

    fn labelled<'a>(directory: &'a ServiceDirectory, device_id: &str) -> Vec<&'a str> {
        directory
            .list(device_id)
            .into_iter()
            .map(ServiceName::as_str)
            .collect()
    }

    #[test]
    fn register_then_list_and_resolve() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal", "files"]))
            .expect("under the caps");

        assert_eq!(labelled(&directory, "dev1"), ["files", "terminal"]);
        assert_eq!(
            directory
                .resolve("dev1", &name("terminal"))
                .map(ServiceName::as_str),
            Some("terminal")
        );
        assert_eq!(directory.total(), 2);
    }

    #[test]
    fn resolve_and_list_are_per_device() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal"]))
            .expect("under the caps");

        assert_eq!(directory.resolve("dev2", &name("terminal")), None);
        assert!(labelled(&directory, "dev2").is_empty());
    }

    #[test]
    fn an_unknown_device_is_empty_not_an_error() {
        let directory = ServiceDirectory::new();

        assert_eq!(directory.resolve("nobody", &name("terminal")), None);
        assert!(labelled(&directory, "nobody").is_empty());
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn duplicate_registration_is_idempotent() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal", "terminal"]))
            .expect("under the caps");
        directory
            .register("dev1", &names(&["terminal"]))
            .expect("a repeat is not an error");

        assert_eq!(labelled(&directory, "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);

        // The same name on another device is a different registration.
        directory
            .register("dev2", &names(&["terminal"]))
            .expect("under the caps");
        assert_eq!(directory.total(), 2);
    }

    #[test]
    fn empty_registration_creates_no_row() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &[])
            .expect("nothing to store is not an error");

        assert!(labelled(&directory, "dev1").is_empty());
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn per_device_cap_is_enforced_atomically() {
        let mut directory = ServiceDirectory::new();
        let full: Vec<ServiceName> = (0..MAX_SERVICES_PER_DEVICE)
            .map(|index| name(&format!("svc-{index:02}")))
            .collect();
        directory
            .register("dev1", &full)
            .expect("exactly the cap fits");
        assert_eq!(directory.list("dev1").len(), MAX_SERVICES_PER_DEVICE);

        // A device at the cap may repeat what it has...
        directory
            .register("dev1", &names(&["svc-00"]))
            .expect("a repeat is not a new name");
        // ...but one more name is refused, and the batch leaves no trace.
        assert_eq!(
            directory.register("dev1", &names(&["svc-00", "one-more"])),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
        assert_eq!(directory.list("dev1").len(), MAX_SERVICES_PER_DEVICE);
        assert_eq!(directory.resolve("dev1", &name("one-more")), None);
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
                .register(&format!("dev{device:02}"), &batch)
                .expect("the directory fills to the total cap");
        }
        assert_eq!(directory.total(), MAX_SERVICES_TOTAL);

        assert_eq!(
            directory.register("one-more-device", &names(&["terminal"])),
            Err(DirectoryError::TotalCap {
                cap: MAX_SERVICES_TOTAL
            })
        );
        assert_eq!(directory.total(), MAX_SERVICES_TOTAL);
        assert_eq!(
            directory.resolve("one-more-device", &name("terminal")),
            None
        );
    }

    #[test]
    fn replace_is_the_whole_claim_not_an_extension() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal", "files"]))
            .expect("under the caps");

        directory
            .replace("dev1", &names(&["terminal"]))
            .expect("under the caps");

        assert_eq!(labelled(&directory, "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);
        assert_eq!(directory.resolve("dev1", &name("files")), None);
    }

    #[test]
    fn replace_with_nothing_removes_the_row() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal"]))
            .expect("under the caps");

        directory
            .replace("dev1", &[])
            .expect("nothing to store is not an error");

        assert!(labelled(&directory, "dev1").is_empty());
        assert_eq!(directory.total(), 0);
    }

    #[test]
    fn a_refused_replace_keeps_the_previous_set() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal"]))
            .expect("under the caps");
        let too_many: Vec<ServiceName> = (0..=MAX_SERVICES_PER_DEVICE)
            .map(|index| name(&format!("svc-{index:02}")))
            .collect();

        assert_eq!(
            directory.replace("dev1", &too_many),
            Err(DirectoryError::PerDeviceCap {
                cap: MAX_SERVICES_PER_DEVICE
            })
        );
        assert_eq!(labelled(&directory, "dev1"), ["terminal"]);
        assert_eq!(directory.total(), 1);
    }

    #[test]
    fn remove_forgets_the_row_and_its_names() {
        let mut directory = ServiceDirectory::new();
        directory
            .register("dev1", &names(&["terminal", "files"]))
            .expect("under the caps");
        directory
            .register("dev2", &names(&["browser"]))
            .expect("under the caps");

        assert!(directory.remove("dev1"));
        assert!(!directory.remove("dev1"), "a second remove finds nothing");

        assert!(labelled(&directory, "dev1").is_empty());
        assert_eq!(directory.resolve("dev1", &name("terminal")), None);
        assert_eq!(directory.total(), 1, "only dev2's name is left");
        assert_eq!(labelled(&directory, "dev2"), ["browser"]);
    }
}
