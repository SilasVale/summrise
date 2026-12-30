//! AI tool profiles and the Access observation store.
//!
//! The final AI surface is lean (D6/Q2 B, design §5): the **core** profile is the default and the
//! **full** profile adds management tools. The two tables below are the one authoritative split
//! the MCP doors filter `tools/list` with and the Access page reads through
//! `GET /api/local/clients`. `txn.*`, `browser.cast`, the operator-only plugin mutations
//! (`plugins.add`/`remove`/`restart`) and the operator-only record purge (`records.manage`) are
//! internal: they appear in neither profile and are never advertised to an AI client (the
//! page/legacy doors still call them). The page's
//! `PINNED_PROFILES` is a copy of this table for the degraded (backend-404) path; this module is
//! the source.
//!
//! Profile choice is **per verified credential key** (`install` for the local install token,
//! `token:<record>` for a fleet token), stored device-local in `<data>/ai-tool-profiles.json`
//! (owner-only, atomic write, corrupt → defaults). A profile only filters `tools/list`: it never
//! grants or removes authorization, and the token's `tools` allowlist intersects the advertised
//! list separately. Legacy/principal doors keep their catalogue unchanged (no profile applies).
//!
//! The observation half is boot-scoped memory: which `/mcp` sessions are alive (install token)
//! and the last activity/clientInfo seen for a fleet token (gateway initialize / target calls).
//! It is display attribution only — never identity, never authorization, never a policy key.

use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use summrise_core::ClientAttribution;

/// The registry profile table: the **core** AI surface (default), in the pinned order.
///
/// Membership is a registry fact (no new tool name here that the registry does not declare; the
/// unit test below checks the partition of the 76-tool registry).
pub(crate) const AI_CORE_TOOLS: &[&str] = &[
    "task.begin",
    "task.update",
    "task.end",
    "task.status",
    "task.list",
    "browser.open",
    "browser.navigate",
    "browser.eval",
    "browser.click",
    "browser.type",
    "browser.screenshot",
    "browser.close",
    "browser.list",
    "terminal.create",
    "terminal.write",
    "terminal.read",
    "terminal.resize",
    "terminal.close",
    "terminal.list",
    "terminal.screen",
    "terminal.goal",
    "runs.exec",
    "runs.status",
    "runs.list",
    "runs.get",
    "files.read",
    "files.write",
    "files.mkdir",
    "files.list",
    "memory.append",
    "memory.update",
    "memory.delete",
    "memory.search",
    "memory.list",
    "memory.export",
    "records.save",
    "records.update",
    "records.delete",
    "records.restore",
    "records.get",
    "records.search",
    "records.list",
    "loops.start",
    "loops.status",
    "loops.stop",
    "loops.list",
    "state.get",
    "host.facts",
    "screen.capture",
];

/// The **full** profile: core plus these management tools (never any core tool, never `txn.*`,
/// `browser.cast` or an operator-only plugin mutation).
pub(crate) const AI_FULL_TOOLS: &[&str] = &[
    "forward.add",
    "forward.remove",
    "forward.list",
    "monitor.add",
    "monitor.remove",
    "monitor.list",
    "monitor.probe",
    "monitor.status",
    "plugins.list",
    "plugins.inspect",
    "plugins.logs",
    "system.process_list",
    "system.process_kill",
    "system.net_test",
    "journal.get",
    "journal.read",
    "journal.day",
    "host.restart",
    "browser.shutdown",
];

/// Registry tools that are **never advertised to an AI client** and are refused on AI doors:
/// the internal legacy transaction machinery and the page's continuous browser cast, plus the
/// operator-only plugin mutations and the operator-only permanent record purge. Installing a
/// plugin runs unsandboxed code as the device user, so `plugins.add`/`remove`/`restart` stay on
/// the page/legacy bridge and are not part of any AI profile; `plugins.list`/`inspect`/`logs`
/// remain in full. `records.manage` is the page's optional purge of recycle-bin records; AI
/// clients use `records.delete`/`records.restore`.
pub(crate) const AI_INTERNAL_TOOLS: &[&str] = &[
    "browser.cast",
    "txn.begin",
    "txn.commit",
    "txn.abort",
    "plugins.add",
    "plugins.remove",
    "plugins.restart",
    "records.manage",
];

/// One AI credential's tools profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AiProfile {
    #[default]
    Core,
    Full,
}

impl AiProfile {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            AiProfile::Core => "core",
            AiProfile::Full => "full",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "core" => Some(AiProfile::Core),
            "full" => Some(AiProfile::Full),
            _ => None,
        }
    }
}

/// Whether `tool` is advertised to an AI client on `profile`.
///
/// `core` lists the core set; `full` lists core plus full. Everything else (including every
/// `txn.*`, `browser.cast` and `plugins.add`/`remove`/`restart`) is hidden in both profiles.
pub(crate) fn profile_allows(profile: AiProfile, tool: &str) -> bool {
    match profile {
        AiProfile::Core => AI_CORE_TOOLS.contains(&tool),
        AiProfile::Full => AI_CORE_TOOLS.contains(&tool) || AI_FULL_TOOLS.contains(&tool),
    }
}

/// The `profiles` table of `GET /api/local/clients`: `{core:{tools}, full:{tools}}`.
pub(crate) fn profiles_json() -> Value {
    json!({
        "core": { "tools": AI_CORE_TOOLS },
        "full": { "tools": AI_FULL_TOOLS },
    })
}

/// The profile file name under `<data>`.
pub(crate) const PROFILE_FILE: &str = "ai-tool-profiles.json";

/// One closed profile-store refusal (HTTP status + closed code + sentence).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProfileError {
    pub(crate) status: u16,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) revision: Option<u64>,
}

impl ProfileError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_profile",
            message: message.into(),
            revision: None,
        }
    }

    fn conflict(current: u64) -> Self {
        Self {
            status: 409,
            code: "profile_conflict",
            message: "the tool profile changed since it was read".to_owned(),
            revision: Some(current),
        }
    }

    fn write_failed(error: std::io::Error) -> Self {
        Self {
            status: 500,
            code: "profile_write_failed",
            message: format!("the tool profile could not be saved: {error}"),
            revision: None,
        }
    }
}

/// The on-disk profile document: closed keys, version 1, internal revision.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileFile {
    v: u8,
    revision: u64,
    updated_at_ms: i64,
    #[serde(default)]
    clients: BTreeMap<String, AiProfile>,
}

impl ProfileFile {
    fn defaults() -> Self {
        Self {
            v: 1,
            revision: 1,
            updated_at_ms: 0,
            clients: BTreeMap::new(),
        }
    }

    fn validate(&self) -> Result<(), ProfileError> {
        if self.v != 1 {
            return Err(ProfileError::invalid("unsupported profile version"));
        }
        if self.revision == 0 || self.revision > crate::operator::policy::MAX_REVISION {
            return Err(ProfileError::invalid("profile revision out of range"));
        }
        if self.clients.len() > 256 {
            return Err(ProfileError::invalid("too many client tool profiles"));
        }
        for key in self.clients.keys() {
            validate_client_key(key)?;
        }
        Ok(())
    }
}

/// Validate a credential key's shape (same closed identifier rule as the approval policy).
pub(crate) fn validate_client_key(key: &str) -> Result<(), ProfileError> {
    if key.is_empty() || key.len() > 128 {
        return Err(ProfileError::invalid(
            "client_key must be 1..=128 characters",
        ));
    }
    if !key
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.'))
    {
        return Err(ProfileError::invalid(
            "client_key must be an identifier (letters, digits, `:`, `_`, `-`, `.`)",
        ));
    }
    Ok(())
}

/// A validated, revision-checked profile change ready to be audited and committed.
#[derive(Clone, Debug)]
pub(crate) struct PlannedProfile {
    file: ProfileFile,
    pub(crate) client_key: String,
    pub(crate) profile: AiProfile,
    pub(crate) previous: AiProfile,
    pub(crate) previous_revision: u64,
    pub(crate) revision: u64,
}

/// The device-local tool-profile store.
pub(crate) struct ProfileStore {
    path: PathBuf,
    inner: Mutex<ProfileFile>,
}

impl ProfileStore {
    /// Load `<data>/ai-tool-profiles.json`; a missing file is the defaults (every credential
    /// `core`); a corrupt or unreadable file logs and falls back to the defaults.
    pub(crate) fn load(data: &Path) -> Self {
        let path = data.join(PROFILE_FILE);
        let file = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<ProfileFile>(&bytes) {
                Ok(file) => match file.validate() {
                    Ok(()) => file,
                    Err(error) => {
                        eprintln!(
                            "summrise-device: tool profiles at {} are invalid ({}); \
                             falling back to the core profile for every credential",
                            path.display(),
                            error.message
                        );
                        ProfileFile::defaults()
                    }
                },
                Err(error) => {
                    eprintln!(
                        "summrise-device: tool profiles at {} are unreadable ({error}); \
                         falling back to the core profile for every credential",
                        path.display()
                    );
                    ProfileFile::defaults()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => ProfileFile::defaults(),
            Err(error) => {
                eprintln!(
                    "summrise-device: tool profiles at {} could not be read ({error}); \
                     falling back to the core profile for every credential",
                    path.display()
                );
                ProfileFile::defaults()
            }
        };
        Self {
            path,
            inner: Mutex::new(file),
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// The effective profile for one verified credential key (unlisted keys are `core`).
    pub(crate) fn profile_for(&self, client_key: &str) -> AiProfile {
        self.lock()
            .clients
            .get(client_key)
            .copied()
            .unwrap_or(AiProfile::Core)
    }

    /// Validate and revision-check a profile change without changing anything.
    pub(crate) fn plan_set(
        &self,
        client_key: &str,
        profile: AiProfile,
    ) -> Result<PlannedProfile, ProfileError> {
        validate_client_key(client_key)?;
        let inner = self.lock();
        let current = &*inner;
        let previous = current
            .clients
            .get(client_key)
            .copied()
            .unwrap_or(AiProfile::Core);
        let revision = current
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= crate::operator::policy::MAX_REVISION)
            .ok_or_else(|| ProfileError::invalid("profile revision out of range"))?;
        let mut file = current.clone();
        file.revision = revision;
        file.clients.insert(client_key.to_owned(), profile);
        file.validate()?;
        Ok(PlannedProfile {
            file,
            client_key: client_key.to_owned(),
            profile,
            previous,
            previous_revision: current.revision,
            revision,
        })
    }

    /// Commit a planned change: re-check the revision under the lock, write the file atomically
    /// (owner-only) and only then swap the in-memory document.
    pub(crate) fn commit(
        &self,
        mut planned: PlannedProfile,
        now_ms: i64,
    ) -> Result<(), ProfileError> {
        let mut inner = self.lock();
        if inner.revision != planned.previous_revision {
            return Err(ProfileError::conflict(inner.revision));
        }
        planned.file.updated_at_ms = now_ms;
        planned.file.validate()?;
        let bytes = serde_json::to_vec_pretty(&planned.file).map_err(|error| {
            ProfileError::invalid(format!("profiles could not be serialized: {error}"))
        })?;
        write_atomic(&self.path, &bytes).map_err(ProfileError::write_failed)?;
        *inner = planned.file;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ProfileFile> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Owner-only atomic write: a sibling temp file (mode 0600 on Unix) renamed over the target.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("json.tmp-{}", std::process::id()));
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&temp, path)?;
    Ok(())
}

// ── Access observations (boot-scoped memory) ─────────────────────────────────────────────────

/// A `/mcp/all` fleet-token holder counts as recently active for this long (there is no stateful
/// connection to observe; stateless calls are the only signal).
pub(crate) const FLEET_ACTIVE_WINDOW_MS: i64 = 60_000;
/// Bounded session/boot history for the install-token row.
const MAX_INSTALL_SESSIONS: usize = 64;
/// Bounded fleet-token observation map.
const MAX_FLEET_OBSERVED: usize = 256;

struct InstallObservation {
    /// Weak handle on the stateful `/mcp` session: alive exactly while the rmcp session lives.
    session: Weak<dyn Any + Send + Sync>,
    client: Option<ClientAttribution>,
    last_seen_ms: i64,
}

struct FleetObservation {
    client: Option<ClientAttribution>,
    last_seen_ms: Option<i64>,
}

#[derive(Default)]
struct ObservedInner {
    install: Vec<InstallObservation>,
    fleet: BTreeMap<String, FleetObservation>,
}

/// What the Access list shows for one credential's observed activity (display only).
#[derive(Clone, Debug, Default)]
pub(crate) struct ObservedClient {
    pub(crate) client: Option<ClientAttribution>,
    pub(crate) last_seen_ms: Option<i64>,
    pub(crate) connected: bool,
}

/// Boot-scoped observation of AI credentials: live `/mcp` sessions and fleet-token activity.
#[derive(Default)]
pub(crate) struct AccessObservation {
    inner: Mutex<ObservedInner>,
}

impl AccessObservation {
    fn lock(&self) -> std::sync::MutexGuard<'_, ObservedInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn prune_install(inner: &mut ObservedInner) {
        // Drop dead sessions only when the history is at its cap: a dead entry still carries the
        // credential's `last_seen_ms` and last `clientInfo` for the Access list.
        if inner.install.len() < MAX_INSTALL_SESSIONS {
            return;
        }
        inner
            .install
            .retain(|entry| entry.session.strong_count() > 0);
        if inner.install.len() >= MAX_INSTALL_SESSIONS {
            let drop_count = inner.install.len() - MAX_INSTALL_SESSIONS + 1;
            inner.install.drain(..drop_count);
        }
    }

    /// Record one stateful `/mcp` session at `initialize` (fresh clientInfo and last seen).
    pub(crate) fn note_install_session(
        &self,
        session: &Arc<dyn Any + Send + Sync>,
        client: Option<ClientAttribution>,
        now_ms: i64,
    ) {
        let mut inner = self.lock();
        Self::prune_install(&mut inner);
        let weak = Arc::downgrade(session);
        if let Some(entry) = inner
            .install
            .iter_mut()
            .find(|entry| Weak::ptr_eq(&entry.session, &weak))
        {
            if client.is_some() {
                entry.client = client;
            }
            entry.last_seen_ms = entry.last_seen_ms.max(now_ms);
            return;
        }
        inner.install.push(InstallObservation {
            session: weak,
            client,
            last_seen_ms: now_ms,
        });
    }

    /// Record activity on an existing `/mcp` session (`tools/list` / `tools/call`).
    pub(crate) fn note_install_activity(
        &self,
        session: &Arc<dyn Any + Send + Sync>,
        client: Option<ClientAttribution>,
        now_ms: i64,
    ) {
        let mut inner = self.lock();
        let weak = Arc::downgrade(session);
        if let Some(entry) = inner
            .install
            .iter_mut()
            .find(|entry| Weak::ptr_eq(&entry.session, &weak))
        {
            if client.is_some() {
                entry.client = client;
            }
            entry.last_seen_ms = entry.last_seen_ms.max(now_ms);
            return;
        }
        Self::prune_install(&mut inner);
        inner.install.push(InstallObservation {
            session: weak,
            client,
            last_seen_ms: now_ms,
        });
    }

    /// The install credential's observed state: connected while any `/mcp` session is alive.
    pub(crate) fn install_view(&self) -> ObservedClient {
        let inner = self.lock();
        let connected = inner
            .install
            .iter()
            .any(|entry| entry.session.strong_count() > 0);
        let last_seen_ms = inner.install.iter().map(|entry| entry.last_seen_ms).max();
        let client = inner
            .install
            .iter()
            .filter(|entry| entry.client.is_some())
            .max_by_key(|entry| entry.last_seen_ms)
            .and_then(|entry| entry.client.clone());
        ObservedClient {
            client,
            last_seen_ms: last_seen_ms.filter(|value| *value > 0),
            connected,
        }
    }

    /// Record fleet-token activity on this device. `client` is present only from the gateway's
    /// `initialize` (`last initialize wins`); calls refresh `last_seen_ms` only.
    pub(crate) fn note_fleet_activity(
        &self,
        token_id: &str,
        client: Option<ClientAttribution>,
        now_ms: i64,
    ) {
        if token_id.is_empty() {
            return;
        }
        let mut inner = self.lock();
        if !inner.fleet.contains_key(token_id) && inner.fleet.len() >= MAX_FLEET_OBSERVED {
            // Evict the stalest observation when the map is full.
            if let Some(stalest) = inner
                .fleet
                .iter()
                .min_by_key(|(_, entry)| entry.last_seen_ms.unwrap_or(i64::MIN))
                .map(|(key, _)| key.clone())
            {
                inner.fleet.remove(&stalest);
            }
        }
        let entry = inner
            .fleet
            .entry(token_id.to_owned())
            .or_insert(FleetObservation {
                client: None,
                last_seen_ms: None,
            });
        if client.is_some() {
            entry.client = client;
        }
        entry.last_seen_ms = Some(entry.last_seen_ms.map_or(now_ms, |prev| prev.max(now_ms)));
    }

    /// One fleet token's observed state. Stateless `/mcp/all`: `connected` is recent holder
    /// activity (within [`FLEET_ACTIVE_WINDOW_MS`]), never a claimed live connection.
    pub(crate) fn fleet_view(&self, token_id: &str, now_ms: i64) -> ObservedClient {
        let inner = self.lock();
        let Some(entry) = inner.fleet.get(token_id) else {
            return ObservedClient::default();
        };
        let last_seen_ms = entry.last_seen_ms;
        let connected = last_seen_ms.is_some_and(|seen| {
            let age = now_ms.saturating_sub(seen);
            (0..=FLEET_ACTIVE_WINDOW_MS).contains(&age)
        });
        ObservedClient {
            client: entry.client.clone(),
            last_seen_ms,
            connected,
        }
    }
}

/// The Access half of the process's operator state: the profile store and the observations.
pub(crate) struct AccessState {
    pub(crate) profiles: ProfileStore,
    pub(crate) observed: AccessObservation,
}

impl AccessState {
    pub(crate) fn load(data: &Path) -> Self {
        Self {
            profiles: ProfileStore::load(data),
            observed: AccessObservation::default(),
        }
    }

    /// The profile that applies to an AI caller's verified credential key.
    pub(crate) fn profile_for_key(&self, key: &str) -> AiProfile {
        self.profiles.profile_for(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> crate::test_support::TempDir {
        crate::test_support::TempDir::new(label)
    }

    fn registry_names() -> Vec<&'static str> {
        summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .map(|tool| tool.name)
            .collect()
    }

    #[test]
    fn the_profile_tables_partition_the_registry_and_hide_txn_and_cast() {
        let registry = registry_names();
        assert_eq!(registry.len(), 76, "the built-in catalogue count");
        for tool in AI_CORE_TOOLS {
            assert!(
                registry.contains(tool),
                "core profile names `{tool}`, which the registry does not declare"
            );
        }
        for tool in AI_FULL_TOOLS {
            assert!(
                registry.contains(tool),
                "full profile names `{tool}`, which the registry does not declare"
            );
        }
        for tool in AI_CORE_TOOLS {
            assert!(
                !AI_FULL_TOOLS.contains(tool),
                "`{tool}` appears in both profiles"
            );
        }
        let mut hidden: Vec<&str> = registry
            .iter()
            .copied()
            .filter(|tool| !AI_CORE_TOOLS.contains(tool) && !AI_FULL_TOOLS.contains(tool))
            .collect();
        hidden.sort_unstable();
        let mut expected_hidden = AI_INTERNAL_TOOLS.to_vec();
        expected_hidden.sort_unstable();
        assert_eq!(
            hidden, expected_hidden,
            "every registry tool is in exactly one of core, full or internal (never advertised)"
        );
        // The profile partition is a pinned fact: 49 core + 19 full-only advertised (68), plus
        // 8 internal/operator-only tools of the 76-tool registry.
        assert_eq!(AI_CORE_TOOLS.len(), 49, "core profile size");
        assert_eq!(AI_FULL_TOOLS.len(), 19, "full-only profile size");
        assert_eq!(AI_INTERNAL_TOOLS.len(), 8, "internal/operator-only size");
        for tool in ["plugins.list", "plugins.inspect", "plugins.logs"] {
            assert!(
                AI_FULL_TOOLS.contains(&tool),
                "plugin read/management `{tool}` stays in full"
            );
            assert!(profile_allows(AiProfile::Full, tool), "{tool} full-allowed");
        }
        for tool in [
            "txn.begin",
            "txn.commit",
            "txn.abort",
            "browser.cast",
            "plugins.add",
            "plugins.remove",
            "plugins.restart",
            "records.manage",
        ] {
            assert!(AI_INTERNAL_TOOLS.contains(&tool), "{tool} is internal");
            assert!(!AI_CORE_TOOLS.contains(&tool), "{tool} is not in core");
            assert!(!AI_FULL_TOOLS.contains(&tool), "{tool} is not in full");
            assert!(
                !profile_allows(AiProfile::Core, tool),
                "{tool} hidden in core"
            );
            assert!(
                !profile_allows(AiProfile::Full, tool),
                "{tool} hidden in full"
            );
        }
        // Full is a strict superset of core; no management tool leaks into core.
        for tool in AI_FULL_TOOLS {
            assert!(profile_allows(AiProfile::Full, tool));
            assert!(
                !profile_allows(AiProfile::Core, tool),
                "{tool} is full-only"
            );
        }
        for tool in AI_CORE_TOOLS {
            assert!(profile_allows(AiProfile::Core, tool));
            assert!(profile_allows(AiProfile::Full, tool));
        }
        let json = profiles_json();
        assert_eq!(
            json["core"]["tools"].as_array().unwrap().len(),
            AI_CORE_TOOLS.len()
        );
        assert_eq!(
            json["full"]["tools"].as_array().unwrap().len(),
            AI_FULL_TOOLS.len()
        );
    }

    #[test]
    fn profiles_default_to_core_round_trip_through_the_file_and_reset_on_corruption() {
        let dir = dir("profiles-roundtrip");
        let store = ProfileStore::load(dir.as_ref());
        assert_eq!(store.revision(), 1);
        assert_eq!(store.profile_for("install"), AiProfile::Core);
        assert_eq!(store.profile_for("token:abc"), AiProfile::Core);

        let planned = store
            .plan_set("token:abc", AiProfile::Full)
            .expect("valid plan");
        assert_eq!(planned.previous, AiProfile::Core);
        assert_eq!(planned.revision, 2);
        store.commit(planned, 12_345).expect("commit");
        assert_eq!(store.profile_for("token:abc"), AiProfile::Full);
        assert_eq!(store.profile_for("install"), AiProfile::Core);
        assert_eq!(store.revision(), 2);

        // A reload reads the same choice; only the edited credential changed.
        let reloaded = ProfileStore::load(dir.as_ref());
        assert_eq!(reloaded.revision(), 2);
        assert_eq!(reloaded.profile_for("token:abc"), AiProfile::Full);
        assert_eq!(reloaded.profile_for("install"), AiProfile::Core);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.join(PROFILE_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the profile file is owner-only");
        }

        // Two plans from the same revision: the first wins, the second is refused without writing.
        let first = reloaded.plan_set("install", AiProfile::Full).expect("plan");
        let second = reloaded
            .plan_set("token:abc", AiProfile::Core)
            .expect("plan");
        reloaded.commit(first, 20_000).expect("first commit");
        let error = reloaded.commit(second, 20_001).unwrap_err();
        assert_eq!((error.status, error.code), (409, "profile_conflict"));
        assert_eq!(error.revision, Some(3));
        assert_eq!(reloaded.profile_for("token:abc"), AiProfile::Full);

        // Corrupt, wrong-version and unknown-key documents all fall back to core defaults.
        for (name, bytes) in [
            ("garbage", b"{not json".to_vec()),
            (
                "version",
                br#"{"v":2,"revision":9,"updated_at_ms":5,"clients":{"install":"full"}}"#.to_vec(),
            ),
            (
                "unknown-field",
                br#"{"v":1,"revision":9,"updated_at_ms":5,"clients":{"install":"full"},"extra":1}"#
                    .to_vec(),
            ),
            (
                "bad-profile",
                br#"{"v":1,"revision":9,"updated_at_ms":5,"clients":{"install":"everything"}}"#
                    .to_vec(),
            ),
            (
                "bad-key",
                br#"{"v":1,"revision":9,"updated_at_ms":5,"clients":{"bad key!":"full"}}"#.to_vec(),
            ),
        ] {
            let path = dir.join(&format!("corrupt-{name}"));
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(PROFILE_FILE), bytes).unwrap();
            let store = ProfileStore::load(&path);
            assert_eq!(store.revision(), 1, "{name}");
            assert_eq!(store.profile_for("install"), AiProfile::Core, "{name}");
        }
    }

    #[test]
    fn validation_refuses_bad_keys_and_profiles_are_closed_words() {
        let dir = dir("profiles-validate");
        let store = ProfileStore::load(dir.as_ref());
        assert_eq!(AiProfile::parse("core"), Some(AiProfile::Core));
        assert_eq!(AiProfile::parse("full"), Some(AiProfile::Full));
        assert_eq!(AiProfile::parse("everything"), None);
        let error = store.plan_set("bad key!", AiProfile::Full).unwrap_err();
        assert_eq!((error.status, error.code), (400, "invalid_profile"));
    }

    #[test]
    fn install_sessions_are_connected_only_while_alive_and_last_seen_survives() {
        let observed = AccessObservation::default();
        let session: Arc<dyn Any + Send + Sync> = Arc::new(7u8);
        let client = ClientAttribution::sanitized("DeepSeek Harness", Some("0.4.0"));
        observed.note_install_session(&session, client.clone(), 1_000);
        let view = observed.install_view();
        assert!(view.connected);
        assert_eq!(view.last_seen_ms, Some(1_000));
        assert_eq!(view.client.as_ref().unwrap().name, "DeepSeek Harness");

        observed.note_install_activity(&session, None, 2_000);
        let view = observed.install_view();
        assert_eq!(view.last_seen_ms, Some(2_000));
        assert_eq!(view.client.as_ref().unwrap().name, "DeepSeek Harness");

        drop(session);
        let view = observed.install_view();
        assert!(
            !view.connected,
            "the session handle dropped with the session"
        );
        assert_eq!(view.last_seen_ms, Some(2_000), "last seen is history");
    }

    #[test]
    fn fleet_activity_marks_recent_holders_connected_and_keeps_last_initialize() {
        let observed = AccessObservation::default();
        assert!(observed.fleet_view("t1", 1_000).last_seen_ms.is_none());
        let first = ClientAttribution::sanitized("DSH", Some("0.1.0"));
        observed.note_fleet_activity("t1", first, 1_000);
        let view = observed.fleet_view("t1", 2_000);
        assert!(view.connected);
        assert_eq!(
            view.client.as_ref().unwrap().version.as_deref(),
            Some("0.1.0")
        );

        // A later initialize replaces the client; a call refreshes last seen without erasing it.
        let second = ClientAttribution::sanitized("DSH", Some("0.2.0"));
        observed.note_fleet_activity("t1", second, 5_000);
        observed.note_fleet_activity("t1", None, 6_000);
        let view = observed.fleet_view("t1", 7_000);
        assert_eq!(
            view.client.as_ref().unwrap().version.as_deref(),
            Some("0.2.0")
        );
        assert_eq!(view.last_seen_ms, Some(6_000));
        // Once the window passes, the stateless door is no longer claimed connected.
        let stale = observed.fleet_view("t1", 6_000 + FLEET_ACTIVE_WINDOW_MS + 1);
        assert!(!stale.connected);
        assert_eq!(stale.last_seen_ms, Some(6_000));
        // Another token is isolated.
        assert!(observed.fleet_view("t2", 6_000).last_seen_ms.is_none());
    }
}
