//! The node view: one device as a typed, derived answer to "what is this and what does it offer".
//!
//! A **node** is one device's identity plus the services it offers. There is no second identity and
//! no new credential here: the node id is the Ed25519 peer id the device already keeps in
//! `<data>/identity.key`, the same key the console channel, the mesh and a console grant name. The
//! view is derived and read-only - it reads the identity (it never mints one), the capability
//! registry and the configured panel port, and it persists nothing.
//!
//! The panel is an address, not a service: [`NodePanel::uri`] derives `panel://<node id>` at the
//! door, and the device never registers it. The one registered member stays
//! `ServiceRegistration` v1, built here so the node module is its single source.

// P2-2's console identity check is the view's first runtime reader; the rest of the view is
// exercised by this module's tests, so it is not dead - only not yet wired.
#![allow(dead_code)]

#[cfg(test)]
use summrise_protocol::ServiceName;

#[cfg(test)]
use crate::config::Config;

mod registration;
#[cfg(test)]
pub(crate) use self::registration::registration;
pub(crate) use self::registration::service_names;

mod panel;
#[cfg(test)]
pub(crate) use self::panel::Node;
#[allow(unused_imports)] // NodePanel is named by the module doc and the node tests only
pub(crate) use self::panel::NodePanel;

mod id;
pub(crate) use self::id::{NodeId, NodeIdError};

mod error;
pub(crate) use self::error::NodeError;

mod workspace_pin;
pub(crate) use self::workspace_pin::{PersistedPin, PinMismatch, WorkspacePin};

mod pin_file;
// PinStore/PinFileError are named by the pin tests until boot wiring reads them.
#[allow(unused_imports)]
pub(crate) use self::pin_file::{PinFileError, PinStore};

mod epoch;
#[allow(unused_imports)] // raise/confirm are named by the inline tests only
pub(crate) use self::epoch::{
    admit_credential_epoch, admit_credential_epoch_with, admit_epoch, boot_pin, confirm,
    confirm_pin, confirm_pin_with, current_pin, load_or_seed, merge_pin, merge_pin_with,
    persisted_floor, pin_persist_degraded, process_floor_from, process_min_epoch, raise, raise_pin,
    raise_pin_with, seed_pin, EpochRefusal, PinUpdateError, SeededPin,
};
#[cfg(test)]
pub(crate) use self::epoch::{
    pin_store_for_test, process_floor_for_test, process_floor_with_env_for_test, EPOCH_TEST_LOCK,
};

#[cfg(test)]
mod tests;
