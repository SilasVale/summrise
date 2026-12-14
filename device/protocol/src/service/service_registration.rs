//! The services a device offers, announced on its channel when it connects.

use serde::{Deserialize, Deserializer, Serialize};

use super::{ServiceName, MAX_SERVICES_PER_REGISTRATION, SERVICE_REGISTRATION_VERSION};

/// The services a device offers, announced on its channel when it connects.
///
/// **ADDITIVE AND OPTIONAL, SO BOTH SIDES STAY COMPATIBLE.** An older device sends no registration
/// at all, and an older console ignores a member of the status frame it does not know. `v` is the
/// shape's version: a reader that does not know it ignores the whole registration rather than
/// reading today's members into a shape whose meaning may have changed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRegistration {
    /// The shape's version; [`SERVICE_REGISTRATION_VERSION`] is the one this build writes.
    #[serde(default)]
    pub v: u8,
    /// The names this device offers; at most [`MAX_SERVICES_PER_REGISTRATION`] on the wire.
    #[serde(default, deserialize_with = "bounded_names")]
    pub names: Vec<ServiceName>,
}

impl ServiceRegistration {
    /// The registration this build sends for `names`.
    pub fn new(names: Vec<ServiceName>) -> Self {
        Self {
            v: SERVICE_REGISTRATION_VERSION,
            names,
        }
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == SERVICE_REGISTRATION_VERSION
    }
}

/// [`ServiceRegistration::names`] on the wire: validated per name by [`ServiceName`], and bounded
/// as a list so one frame cannot make the reader hold more than the directory could ever store.
fn bounded_names<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<ServiceName>, D::Error> {
    let names = Vec::<ServiceName>::deserialize(deserializer)?;
    if names.len() > MAX_SERVICES_PER_REGISTRATION {
        return Err(serde::de::Error::custom(format!(
            "a service registration carries at most {MAX_SERVICES_PER_REGISTRATION} names, \
             this one carries {}",
            names.len()
        )));
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_is_a_versioned_bounded_list_of_names() {
        let registration = ServiceRegistration::new(vec![
            ServiceName::parse("browser").expect("valid"),
            ServiceName::parse("files").expect("valid"),
        ]);
        let value = serde_json::to_value(&registration).expect("serializes");
        assert_eq!(
            value,
            serde_json::json!({ "v": SERVICE_REGISTRATION_VERSION, "names": ["browser", "files"] })
        );
        assert_eq!(
            serde_json::from_value::<ServiceRegistration>(value).expect("deserializes"),
            registration
        );
        assert!(registration.understood());
    }

    #[test]
    fn registration_revalidates_every_name_on_read() {
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": ["Terminal"] })
        )
        .is_err());
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": ["a..b"] })
        )
        .is_err());
    }

    #[test]
    fn registration_refuses_more_names_than_the_cap() {
        let names: Vec<String> = (0..=MAX_SERVICES_PER_REGISTRATION)
            .map(|index| format!("svc-{index:02}"))
            .collect();
        assert!(serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": names })
        )
        .is_err());

        let full: Vec<String> = (0..MAX_SERVICES_PER_REGISTRATION)
            .map(|index| format!("svc-{index:02}"))
            .collect();
        let read = serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": 1, "names": full }),
        )
        .expect("exactly the cap fits");
        assert_eq!(read.names.len(), MAX_SERVICES_PER_REGISTRATION);
    }

    #[test]
    fn registration_without_names_reads_as_empty() {
        let read = serde_json::from_value::<ServiceRegistration>(serde_json::json!({ "v": 1 }))
            .expect("the list is optional");
        assert!(read.names.is_empty());
    }

    #[test]
    fn an_unknown_version_is_not_understood() {
        let read = serde_json::from_value::<ServiceRegistration>(
            serde_json::json!({ "v": SERVICE_REGISTRATION_VERSION + 1, "names": ["terminal"] }),
        )
        .expect("a newer shape still parses");
        assert!(!read.understood());
    }
}
