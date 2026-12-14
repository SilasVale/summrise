//! The services this device offers and the registration the status frame carries.
//!
//! Split from `node.rs` by cluster.

use summrise_protocol::{ServiceName, ServiceRegistration};

/// The service names this device offers: one per capability the registry declares.
///
/// The registry is the device's own declaration of what it serves, so the directory's names are
/// read from it rather than kept as a second list that could drift. Every capability name is a
/// valid [`ServiceName`] (a test asserts it), so an invalid one is a programming error, not a
/// runtime state.
pub(crate) fn service_names() -> Vec<ServiceName> {
    summrise_core::registry::CAPABILITIES
        .iter()
        .map(|capability| {
            ServiceName::parse(capability.name).expect("every capability name is a service name")
        })
        .collect()
}

/// The `services` member of the status frame: the device's one registration shape.
///
/// The node module is its single source. It derives from the capability registry alone, so the
/// frame does not need an identity or a panel to say what the device offers.
pub(crate) fn registration() -> ServiceRegistration {
    ServiceRegistration::new(service_names())
}
