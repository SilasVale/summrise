//! The entry's service directory (C4): what peer offers which service, in this
//! entry's workspace, learned from signed facts and answered through the protocol
//! directory wire.
//!
//! The store is populated only from route grants this entry has already verified
//! (signature, caller, expiry — see `super::browser::check_route`): a registration
//! is a signed routing fact, never a peer's self-announcement this door chose to
//! believe. Answers go through [`DirectoryResolution::resolve`], so the wire's own
//! rules decide — a foreign workspace's entry is dropped, never named, and an
//! entry below the caller's epoch pin is stale.
//!
//! The directory answers *who offers this service*; it never mints authority. A
//! call still needs a signed route grant (console or, later, the device control
//! role) and the target's one admission. When no router leg is configured, the
//! directory only decides the refusal spelling: no known offerer is the closed
//! `unknown`, a known offerer with no route to ask is `unavailable`.
//!
//! Storage is bounded twice, mirroring the console directory's caps: services
//! per `(workspace, node)` and registrations in total. A refused insert changes
//! nothing.

use std::collections::BTreeMap;
use std::sync::Mutex;

use summrise_protocol::directory::{DirectoryQuery, DirectoryRegistration, DirectoryResolution};
use summrise_protocol::ServiceName;

/// The most services one `(workspace, node)` may hold in this entry's directory.
pub(crate) const MAX_SERVICES_PER_DEVICE: usize = 64;

/// The most registrations this entry's directory holds in total.
pub(crate) const MAX_REGISTRATIONS_TOTAL: usize = 4096;

/// One stored registration, keyed by everything that identifies the offer:
/// `(workspace, node_id, service, peer_id)`. The epoch rides along and only ever
/// rises for a key — revocation is monotonic, so a stale re-issue cannot lower it.
type DirectoryKey = (String, String, ServiceName, String);

#[derive(Default)]
struct Inner {
    by_key: BTreeMap<DirectoryKey, DirectoryRegistration>,
}

/// The entry-local directory: bounded, in memory, rebuilt from verified route
/// facts as calls pass through this door.
#[derive(Default)]
pub(crate) struct DirectoryStore {
    inner: Mutex<Inner>,
}

impl DirectoryStore {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record one registration. Returns `true` when the store now holds it: a new
    /// key under both caps, or an epoch raise on an existing key. A stale epoch, a
    /// per-device overflow and a total overflow change nothing and return `false`.
    pub(crate) fn insert(&self, registration: DirectoryRegistration) -> bool {
        let key = (
            registration.workspace.clone(),
            registration.node_id.clone(),
            registration.service.clone(),
            registration.peer_id.clone(),
        );
        let mut inner = self.inner.lock().expect("the directory lock");
        if let Some(existing) = inner.by_key.get(&key) {
            if registration.epoch <= existing.epoch {
                return false;
            }
            inner.by_key.insert(key, registration);
            return true;
        }
        let device_services = inner
            .by_key
            .keys()
            .filter(|(workspace, node, _, _)| workspace == &key.0 && node == &key.1)
            .count();
        if device_services >= MAX_SERVICES_PER_DEVICE
            || inner.by_key.len() >= MAX_REGISTRATIONS_TOTAL
        {
            return false;
        }
        inner.by_key.insert(key, registration);
        true
    }

    /// Answer `query` from everything stored: the wire type drops foreign and
    /// stale entries, so the answer never names another workspace's node.
    pub(crate) fn resolve(&self, query: &DirectoryQuery) -> DirectoryResolution {
        let inner = self.inner.lock().expect("the directory lock");
        DirectoryResolution::resolve(query, inner.by_key.values().cloned())
    }

    /// Answer a query built from its parts; a malformed query is the unknown
    /// answer, never an error that could name what was refused.
    pub(crate) fn query(
        &self,
        workspace: &str,
        service: ServiceName,
        epoch: u64,
    ) -> DirectoryResolution {
        match DirectoryQuery::new(workspace, service, epoch) {
            Ok(query) => self.resolve(&query),
            Err(_) => DirectoryResolution::unknown(),
        }
    }

    /// How many registrations the store holds (provisioning observability in tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inner.lock().expect("the directory lock").by_key.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    fn peer(n: u64) -> String {
        format!("{n:064x}")
    }

    fn svc_name(name: &str) -> ServiceName {
        ServiceName::parse(name).expect("a service name")
    }

    fn registration(
        workspace: &str,
        node: u64,
        service: &str,
        epoch: u64,
    ) -> DirectoryRegistration {
        DirectoryRegistration::new(
            workspace,
            &peer(node),
            svc_name(service),
            &peer(node),
            epoch,
        )
        .expect("a registration")
    }

    #[test]
    fn a_registration_answers_only_its_own_workspace() {
        let store = DirectoryStore::new();
        assert!(store.insert(registration(&workspace(7), 1, "state.get", 1)));
        let own = store.query(&workspace(7), svc_name("state.get"), 1);
        assert_eq!(own.candidates.len(), 1);
        assert_eq!(own.candidates[0].peer_id, peer(1));
        let foreign = store.query(&workspace(9), svc_name("state.get"), 1);
        assert!(
            foreign.candidates.is_empty(),
            "never a foreign answer: {foreign:?}"
        );
    }

    #[test]
    fn a_stale_epoch_is_dropped_and_an_equal_epoch_answers() {
        let store = DirectoryStore::new();
        assert!(store.insert(registration(&workspace(7), 1, "state.get", 1)));
        assert!(store
            .query(&workspace(7), svc_name("state.get"), 2)
            .candidates
            .is_empty());
        assert_eq!(
            store
                .query(&workspace(7), svc_name("state.get"), 1)
                .candidates
                .len(),
            1
        );
    }

    #[test]
    fn another_service_is_not_an_answer() {
        let store = DirectoryStore::new();
        assert!(store.insert(registration(&workspace(7), 1, "state.get", 1)));
        assert!(store
            .query(&workspace(7), svc_name("files.list"), 1)
            .candidates
            .is_empty());
    }

    #[test]
    fn an_epoch_raise_replaces_and_a_stale_reissue_changes_nothing() {
        let store = DirectoryStore::new();
        assert!(store.insert(registration(&workspace(7), 1, "state.get", 1)));
        assert!(!store.insert(registration(&workspace(7), 1, "state.get", 1)));
        assert!(store.insert(registration(&workspace(7), 1, "state.get", 3)));
        assert!(!store.insert(registration(&workspace(7), 1, "state.get", 2)));
        let answer = store.query(&workspace(7), svc_name("state.get"), 3);
        assert_eq!(answer.candidates.len(), 1);
        assert_eq!(answer.candidates[0].epoch, 3);
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn per_device_and_total_caps_refuse_without_partial_writes() {
        let store = DirectoryStore::new();
        for index in 0..MAX_SERVICES_PER_DEVICE {
            assert!(
                store.insert(registration(&workspace(7), 1, &format!("svc-{index}"), 1)),
                "service {index} fits"
            );
        }
        assert!(!store.insert(registration(
            &workspace(7),
            1,
            &format!("svc-{MAX_SERVICES_PER_DEVICE}"),
            1
        )));
        assert_eq!(store.len(), MAX_SERVICES_PER_DEVICE);
        // Another node on the same device row is a different row: it still fits.
        assert!(store.insert(registration(&workspace(7), 2, "svc-0", 1)));

        let total = DirectoryStore::new();
        for node in 0..MAX_REGISTRATIONS_TOTAL {
            assert!(total.insert(registration(&workspace(7), node as u64 + 1, "state.get", 1)));
        }
        assert!(!total.insert(registration(
            &workspace(7),
            MAX_REGISTRATIONS_TOTAL as u64 + 1,
            "state.get",
            1
        )));
        assert_eq!(total.len(), MAX_REGISTRATIONS_TOTAL);
    }
}
