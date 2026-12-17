#![allow(dead_code)]
//! Phase 3 first slice owns the host before registry-dispatch callers land;
//! unused-here is expected until then (same posture as `activity_contract`).

//! Minimal `LiveResourceHost` pure logic (Rune architecture Phase 3, first slice).
//!
//! Spec: the 2026-11-29 rune-inspired architecture assessment (historical; git history),
//! "LiveResourceHost boundary". This module owns only the live-resource
//! registry invariants: registration, liveness probing, heartbeat renewal,
//! and expiration reclamation. Time is always injected as millisecond
//! instants; the host reads no wall clock and performs no I/O.
//!
//! The host does **not** authenticate, mint grants, decide destructive
//! permission, open audit records, or dispatch to the terminal/browser/files
//! registries — authorization and audit remain above it, and routing MCP and
//! panel calls through the concrete registries is the remainder of Phase 3.
//!
//! Wiring point with `activity_contract`: resources are classified with the
//! shared [`ResourceGroup`] vocabulary, and [`LiveResourceHost::register_tool`]
//! derives that group through `ResourceGroup::from_tool`, so a tool name and
//! its activity group can never drift apart here. Only the three live
//! families named by the spec (`Terminal`, `Browser`, `Files`) may be
//! registered; `Runs` and `Other` are activity-display groups, not live
//! resources. The `holder`/`session` fields mirror the spec's
//! `ResourceContext` attribution (proven scope, not permission).

use crate::activity_contract::ResourceGroup;
use std::collections::BTreeMap;
use std::fmt;

/// Why a live-resource operation was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LiveResourceError {
    EmptyId,
    EmptyHolder,
    /// The host was built with a zero TTL, so no entry could ever be alive.
    InvalidTtl,
    AlreadyRegistered,
    NotFound,
    /// The entry exists but its expiry instant has been reached; a heartbeat
    /// never resurrects it — the caller must register again (after reclaim).
    Expired,
    /// The group is an activity-display group, not a live-resource family.
    UnsupportedGroup(ResourceGroup),
}

impl fmt::Display for LiveResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyId => f.write_str("live resource id is empty"),
            Self::EmptyHolder => f.write_str("live resource holder is empty"),
            Self::InvalidTtl => f.write_str("live resource ttl is zero"),
            Self::AlreadyRegistered => f.write_str("live resource already registered"),
            Self::NotFound => f.write_str("live resource not found"),
            Self::Expired => f.write_str("live resource expired"),
            Self::UnsupportedGroup(group) => {
                write!(f, "resource group {group:?} is not a live-resource family")
            }
        }
    }
}

/// One registered live resource. Alive iff `now_ms < expires_at_ms`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveResourceEntry {
    pub(crate) id: String,
    pub(crate) group: ResourceGroup,
    pub(crate) holder: String,
    pub(crate) session: Option<String>,
    pub(crate) registered_at_ms: u64,
    pub(crate) last_seen_ms: u64,
    pub(crate) expires_at_ms: u64,
}

impl LiveResourceEntry {
    pub(crate) fn is_alive(&self, now_ms: u64) -> bool {
        now_ms < self.expires_at_ms
    }

    pub(crate) fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

fn is_live_group(group: ResourceGroup) -> bool {
    matches!(
        group,
        ResourceGroup::Terminal | ResourceGroup::Browser | ResourceGroup::Files
    )
}

/// In-memory registry of live resources, keyed by id in sorted order.
pub(crate) struct LiveResourceHost {
    default_ttl_ms: u64,
    resources: BTreeMap<String, LiveResourceEntry>,
}

impl LiveResourceHost {
    pub(crate) fn new(default_ttl_ms: u64) -> Self {
        Self {
            default_ttl_ms,
            resources: BTreeMap::new(),
        }
    }

    /// Register a live resource. A duplicate id is refused and the original
    /// entry is left untouched: ownership never changes by re-registering.
    pub(crate) fn register(
        &mut self,
        now_ms: u64,
        id: &str,
        group: ResourceGroup,
        holder: &str,
        session: Option<&str>,
    ) -> Result<LiveResourceEntry, LiveResourceError> {
        let id = id.trim();
        if id.is_empty() {
            return Err(LiveResourceError::EmptyId);
        }
        let holder = holder.trim();
        if holder.is_empty() {
            return Err(LiveResourceError::EmptyHolder);
        }
        if self.default_ttl_ms == 0 {
            return Err(LiveResourceError::InvalidTtl);
        }
        if !is_live_group(group) {
            return Err(LiveResourceError::UnsupportedGroup(group));
        }
        if self.resources.contains_key(id) {
            return Err(LiveResourceError::AlreadyRegistered);
        }
        let entry = LiveResourceEntry {
            id: id.to_string(),
            group,
            holder: holder.to_string(),
            session: session
                .map(str::trim)
                .filter(|session| !session.is_empty())
                .map(str::to_string),
            registered_at_ms: now_ms,
            last_seen_ms: now_ms,
            expires_at_ms: now_ms.saturating_add(self.default_ttl_ms),
        };
        self.resources.insert(entry.id.clone(), entry.clone());
        Ok(entry)
    }

    /// Register by tool name, deriving the group through the shared
    /// `activity_contract` vocabulary (`ResourceGroup::from_tool`).
    pub(crate) fn register_tool(
        &mut self,
        now_ms: u64,
        tool: &str,
        id: &str,
        holder: &str,
        session: Option<&str>,
    ) -> Result<LiveResourceEntry, LiveResourceError> {
        self.register(now_ms, id, ResourceGroup::from_tool(tool), holder, session)
    }

    /// Liveness probe at an instant: a cloned snapshot when the resource is
    /// present and alive, otherwise `None`. Probing never reclaims; an
    /// expired entry stays registered until [`Self::reclaim_expired`].
    pub(crate) fn probe(&self, now_ms: u64, id: &str) -> Option<LiveResourceEntry> {
        self.resources
            .get(id.trim())
            .filter(|entry| entry.is_alive(now_ms))
            .cloned()
    }

    /// Heartbeat: renew an alive entry's expiry from `now_ms`. An instant
    /// earlier than the last sighting never moves the entry backwards. An
    /// expired entry is refused, not resurrected.
    pub(crate) fn touch(
        &mut self,
        now_ms: u64,
        id: &str,
    ) -> Result<LiveResourceEntry, LiveResourceError> {
        let entry = self
            .resources
            .get_mut(id.trim())
            .ok_or(LiveResourceError::NotFound)?;
        if entry.is_expired(now_ms) {
            return Err(LiveResourceError::Expired);
        }
        entry.last_seen_ms = entry.last_seen_ms.max(now_ms);
        entry.expires_at_ms = entry.last_seen_ms.saturating_add(self.default_ttl_ms);
        Ok(entry.clone())
    }

    /// Reclaim every entry expired at `now_ms`, returning the removed
    /// snapshots sorted by id.
    pub(crate) fn reclaim_expired(&mut self, now_ms: u64) -> Vec<LiveResourceEntry> {
        let expired: Vec<String> = self
            .resources
            .values()
            .filter(|entry| entry.is_expired(now_ms))
            .map(|entry| entry.id.clone())
            .collect();
        expired
            .iter()
            .filter_map(|id| self.resources.remove(id))
            .collect()
    }

    /// Explicitly unregister a resource (the close path), regardless of TTL.
    pub(crate) fn remove(&mut self, id: &str) -> Option<LiveResourceEntry> {
        self.resources.remove(id.trim())
    }

    /// Snapshots of every registered entry, sorted by id.
    pub(crate) fn list(&self) -> Vec<LiveResourceEntry> {
        self.resources.values().cloned().collect()
    }

    /// Alive counts per live family at `now_ms`, in the fixed order
    /// Terminal, Browser, Files. Expired entries are withheld from the
    /// counts but not reclaimed by counting.
    pub(crate) fn count_alive_by_group(&self, now_ms: u64) -> [(ResourceGroup, usize); 3] {
        let mut counts = [
            (ResourceGroup::Terminal, 0usize),
            (ResourceGroup::Browser, 0usize),
            (ResourceGroup::Files, 0usize),
        ];
        for entry in self.resources.values() {
            if !entry.is_alive(now_ms) {
                continue;
            }
            for (group, count) in &mut counts {
                if *group == entry.group {
                    *count += 1;
                }
            }
        }
        counts
    }

    pub(crate) fn len(&self) -> usize {
        self.resources.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.resources.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use crate::activity_contract::ResourceGroup;
    use crate::live_resource::{LiveResourceError, LiveResourceHost};

    fn host() -> LiveResourceHost {
        LiveResourceHost::new(5_000)
    }

    #[test]
    fn register_then_probe_alive_until_expiry_boundary() {
        let mut host = host();
        let entry = host
            .register(
                1_000,
                "term-1",
                ResourceGroup::Terminal,
                "holder-a",
                Some("session-1"),
            )
            .unwrap();
        assert_eq!(entry.id, "term-1");
        assert_eq!(entry.group, ResourceGroup::Terminal);
        assert_eq!(entry.holder, "holder-a");
        assert_eq!(entry.session.as_deref(), Some("session-1"));
        assert_eq!(entry.registered_at_ms, 1_000);
        assert_eq!(entry.last_seen_ms, 1_000);
        assert_eq!(entry.expires_at_ms, 6_000);
        assert!(entry.is_alive(1_000));
        assert!(entry.is_alive(5_999));
        assert!(!entry.is_alive(6_000));
        assert!(entry.is_expired(6_000));

        assert_eq!(host.probe(5_999, "term-1").unwrap().expires_at_ms, 6_000);
        assert_eq!(host.probe(6_000, "term-1"), None);
        assert_eq!(host.probe(1_000, "missing"), None);
    }

    #[test]
    fn expired_probe_does_not_reclaim() {
        let mut host = host();
        host.register(0, "browser-1", ResourceGroup::Browser, "holder-a", None)
            .unwrap();
        assert_eq!(host.probe(5_000, "browser-1"), None);
        assert_eq!(host.len(), 1);
    }

    #[test]
    fn duplicate_register_is_rejected_and_original_unchanged() {
        let mut host = host();
        host.register(100, "term-1", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        let err = host
            .register(200, "term-1", ResourceGroup::Browser, "holder-b", None)
            .unwrap_err();
        assert_eq!(err, LiveResourceError::AlreadyRegistered);
        let entry = host.probe(200, "term-1").unwrap();
        assert_eq!(entry.group, ResourceGroup::Terminal);
        assert_eq!(entry.holder, "holder-a");
        assert_eq!(entry.last_seen_ms, 100);
    }

    #[test]
    fn register_tool_uses_activity_contract_group_mapping() {
        let mut host = host();
        for (tool, id, group) in [
            ("terminal.create", "t1", ResourceGroup::Terminal),
            ("browser.open", "b1", ResourceGroup::Browser),
            ("files.read", "f1", ResourceGroup::Files),
        ] {
            let entry = host
                .register_tool(10, tool, id, "holder-a", Some(""))
                .unwrap();
            assert_eq!(entry.group, group, "{tool}");
            assert_eq!(entry.session, None, "empty session normalizes to None");
        }
        assert_eq!(
            host.register_tool(10, "runs.exec", "r1", "holder-a", None)
                .unwrap_err(),
            LiveResourceError::UnsupportedGroup(ResourceGroup::Runs)
        );
        assert_eq!(
            host.register_tool(10, "mystery.tool", "m1", "holder-a", None)
                .unwrap_err(),
            LiveResourceError::UnsupportedGroup(ResourceGroup::Other)
        );
        assert_eq!(host.len(), 3);
    }

    #[test]
    fn direct_register_rejects_non_live_groups() {
        let mut host = host();
        assert_eq!(
            host.register(0, "r1", ResourceGroup::Runs, "holder-a", None)
                .unwrap_err(),
            LiveResourceError::UnsupportedGroup(ResourceGroup::Runs)
        );
    }

    #[test]
    fn register_rejects_empty_id_empty_holder_and_zero_ttl() {
        let mut host = host();
        assert_eq!(
            host.register(0, "  ", ResourceGroup::Terminal, "holder-a", None)
                .unwrap_err(),
            LiveResourceError::EmptyId
        );
        assert_eq!(
            host.register(0, "t1", ResourceGroup::Terminal, " ", None)
                .unwrap_err(),
            LiveResourceError::EmptyHolder
        );
        let mut zero = LiveResourceHost::new(0);
        assert_eq!(
            zero.register(0, "t1", ResourceGroup::Terminal, "holder-a", None)
                .unwrap_err(),
            LiveResourceError::InvalidTtl
        );
    }

    #[test]
    fn touch_extends_expiry_from_touch_time() {
        let mut host = host();
        host.register(1_000, "term-1", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        let entry = host.touch(3_000, "term-1").unwrap();
        assert_eq!(entry.last_seen_ms, 3_000);
        assert_eq!(entry.expires_at_ms, 8_000);
        assert_eq!(entry.registered_at_ms, 1_000);
        assert!(host.probe(7_999, "term-1").is_some());
    }

    #[test]
    fn touch_after_expiry_errors_and_does_not_resurrect() {
        let mut host = host();
        host.register(1_000, "term-1", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        assert_eq!(
            host.touch(6_000, "term-1").unwrap_err(),
            LiveResourceError::Expired
        );
        assert_eq!(host.probe(6_000, "term-1"), None);
        assert_eq!(host.len(), 1);
        let reclaimed = host.reclaim_expired(6_000);
        assert_eq!(reclaimed.len(), 1);
        assert_eq!(reclaimed[0].last_seen_ms, 1_000);
    }

    #[test]
    fn touch_missing_is_not_found() {
        let mut host = host();
        assert_eq!(
            host.touch(0, "missing").unwrap_err(),
            LiveResourceError::NotFound
        );
    }

    #[test]
    fn touch_with_earlier_now_does_not_move_backwards() {
        let mut host = host();
        host.register(1_000, "term-1", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        let entry = host.touch(500, "term-1").unwrap();
        assert_eq!(entry.last_seen_ms, 1_000);
        assert_eq!(entry.expires_at_ms, 6_000);
    }

    #[test]
    fn reclaim_expired_removes_only_expired_sorted_by_id() {
        let mut host = host();
        host.register(0, "z-old", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        host.register(0, "a-old", ResourceGroup::Browser, "holder-a", None)
            .unwrap();
        host.register(4_000, "fresh", ResourceGroup::Files, "holder-a", None)
            .unwrap();
        let reclaimed = host.reclaim_expired(5_000);
        let ids: Vec<&str> = reclaimed.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["a-old", "z-old"]);
        assert!(host.probe(5_000, "fresh").is_some());
        assert_eq!(host.len(), 1);
        assert!(host.reclaim_expired(5_000).is_empty());
    }

    #[test]
    fn remove_is_explicit_and_idempotent_at_the_api_level() {
        let mut host = host();
        host.register(0, "term-1", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        let entry = host.remove("term-1").unwrap();
        assert_eq!(entry.id, "term-1");
        assert_eq!(host.remove("term-1"), None);
        assert_eq!(host.probe(0, "term-1"), None);
        assert!(host.is_empty());
    }

    #[test]
    fn count_alive_by_group_counts_only_live_at_now_in_fixed_order() {
        let mut host = host();
        host.register(0, "t-old", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        host.register(4_000, "t-live", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        host.register(4_000, "b-live", ResourceGroup::Browser, "holder-a", None)
            .unwrap();
        assert_eq!(
            host.count_alive_by_group(5_000),
            [
                (ResourceGroup::Terminal, 1),
                (ResourceGroup::Browser, 1),
                (ResourceGroup::Files, 0),
            ]
        );
        // Expired entries are withheld from the count but not reclaimed by it.
        assert_eq!(host.len(), 3);
    }

    #[test]
    fn expiry_saturates_at_u64_max() {
        let mut host = LiveResourceHost::new(5_000);
        let entry = host
            .register(
                u64::MAX - 10,
                "t1",
                ResourceGroup::Terminal,
                "holder-a",
                None,
            )
            .unwrap();
        assert_eq!(entry.expires_at_ms, u64::MAX);
    }

    #[test]
    fn list_returns_snapshots_sorted_by_id() {
        let mut host = host();
        host.register(0, "b", ResourceGroup::Browser, "holder-a", None)
            .unwrap();
        host.register(0, "a", ResourceGroup::Terminal, "holder-a", None)
            .unwrap();
        let ids: Vec<String> = host.list().iter().map(|entry| entry.id.clone()).collect();
        assert_eq!(ids, ["a", "b"]);
    }
}
