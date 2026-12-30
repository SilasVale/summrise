//! Device-local approval policy: defaults, file store with revision CAS, and the one policy
//! decision function.
//!
//! A policy is keyed by the verified credential (`install`, `token:<record>`, `principal:<id>`,
//! `grant`), never by `clientInfo` (untrusted display text). The file is owner-only and written
//! atomically; a missing file uses the auto defaults, while a corrupt or unreadable file falls
//! back to a conservative asking scope (never less asking than the defaults).
//! `authorize`'s `Deny` is never overridden here: this only decides `Allow` vs `Ask` for calls the
//! authorization gate did not deny.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use summrise_core::registry;

/// The default `ask_tools`: empty. Routine AI operations (terminal, files, runs, browser and
/// everything else the token/authorization gate allows) execute without a per-call page click.
/// The approval machinery remains available and an operator-configured policy can still list
/// tools here to require a local-page decision; read-only tools never ask.
pub(crate) const DEFAULT_ASK_TOOLS: [&str; 0] = [];

/// Conservative fallback when the policy file exists but is corrupt, invalid or unreadable: ask
/// for the five formerly-default tools and for browser actions. A missing file still uses the
/// automatic defaults; only a present-but-broken file fails closed instead of silently dropping
/// an operator's configured approvals.
const CORRUPT_FALLBACK_ASK_TOOLS: [&str; 5] = [
    "terminal.write",
    "runs.exec",
    "files.write",
    "files.mkdir",
    "host.restart",
];

/// Browser action tools: the class governed by `browser_actions` (default `allow`).
pub(crate) const BROWSER_ACTIONS: [&str; 5] = [
    "browser.open",
    "browser.navigate",
    "browser.eval",
    "browser.click",
    "browser.type",
];

/// The closed read-only set: these never ask and cannot be added to `ask_tools`.
pub(crate) const READ_ONLY_TOOLS: [&str; 34] = [
    "state.get",
    "host.facts",
    "terminal.list",
    "terminal.read",
    "terminal.screen",
    "browser.list",
    "browser.screenshot",
    "browser.cast",
    "files.read",
    "files.list",
    "runs.list",
    "runs.get",
    "runs.status",
    "memory.search",
    "memory.list",
    "memory.export",
    "monitor.list",
    "monitor.status",
    "forward.list",
    "plugins.list",
    "plugins.inspect",
    "plugins.logs",
    "system.process_list",
    "journal.read",
    "journal.day",
    "journal.get",
    "task.status",
    "task.list",
    "screen.capture",
    "records.get",
    "records.search",
    "records.list",
    "loops.status",
    "loops.list",
];

/// Most tool names one policy scope may ask for.
pub(crate) const MAX_ASK_TOOLS: usize = 64;
/// Largest policy revision the CAS arithmetic accepts.
pub(crate) const MAX_REVISION: u64 = u64::MAX / 2;

/// The policy file name under `<data>`.
pub(crate) const POLICY_FILE: &str = "approval-policy.json";

/// Whether `tool` is in the closed read-only set.
pub(crate) fn is_read_only(tool: &str) -> bool {
    READ_ONLY_TOOLS.contains(&tool)
}

/// Whether `tool` is one of the browser action class tools.
pub(crate) fn is_browser_action(tool: &str) -> bool {
    BROWSER_ACTIONS.contains(&tool)
}

/// The browser action policy choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BrowserActionPolicy {
    #[default]
    Allow,
    Ask,
    Inherit,
}

impl BrowserActionPolicy {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            BrowserActionPolicy::Allow => "allow",
            BrowserActionPolicy::Ask => "ask",
            BrowserActionPolicy::Inherit => "inherit",
        }
    }
}

/// One credential's (or the default's) policy scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicyScope {
    pub(crate) ask_tools: Vec<String>,
    pub(crate) browser_actions: BrowserActionPolicy,
}

impl Default for PolicyScope {
    fn default() -> Self {
        Self {
            ask_tools: DEFAULT_ASK_TOOLS
                .iter()
                .map(|tool| (*tool).to_owned())
                .collect(),
            browser_actions: BrowserActionPolicy::Allow,
        }
    }
}

impl PolicyScope {
    /// Validate and normalize one scope: every tool must exist, must not be read-only, at most
    /// `MAX_ASK_TOOLS`, sorted and deduplicated.
    fn normalized(&self) -> Result<PolicyScope, PolicyError> {
        if self.ask_tools.len() > MAX_ASK_TOOLS {
            return Err(PolicyError::invalid(format!(
                "ask_tools may list at most {MAX_ASK_TOOLS} tools"
            )));
        }
        let mut tools: Vec<String> = Vec::new();
        for tool in &self.ask_tools {
            if registry::tool(tool).is_none() {
                return Err(PolicyError::invalid(format!(
                    "`{tool}` is not a tool this device offers"
                )));
            }
            if is_read_only(tool) {
                return Err(PolicyError::invalid(format!(
                    "`{tool}` is read-only and can never ask for approval"
                )));
            }
            if !tools.contains(tool) {
                tools.push(tool.clone());
            }
        }
        tools.sort();
        Ok(PolicyScope {
            ask_tools: tools,
            browser_actions: self.browser_actions,
        })
    }
}

/// The on-disk policy document: closed keys, version 1, revision CAS.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PolicyFile {
    v: u8,
    pub(crate) revision: u64,
    updated_at_ms: i64,
    default: PolicyScope,
    #[serde(default)]
    clients: BTreeMap<String, PolicyScope>,
}

impl PolicyFile {
    fn defaults() -> Self {
        Self {
            v: 1,
            revision: 1,
            updated_at_ms: 0,
            default: PolicyScope::default(),
            clients: BTreeMap::new(),
        }
    }

    /// Fail-closed scope for a policy file that exists but cannot be trusted. Never less asking
    /// than the defaults: the old five tool defaults plus browser-action approval.
    fn corrupt_fallback() -> Self {
        let mut ask_tools: Vec<String> = CORRUPT_FALLBACK_ASK_TOOLS
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect();
        ask_tools.sort();
        Self {
            default: PolicyScope {
                ask_tools,
                browser_actions: BrowserActionPolicy::Ask,
            },
            ..Self::defaults()
        }
    }

    fn validate(&self) -> Result<(), PolicyError> {
        if self.v != 1 {
            return Err(PolicyError::invalid("unsupported policy version"));
        }
        if self.revision == 0 || self.revision > MAX_REVISION {
            return Err(PolicyError::invalid("policy revision out of range"));
        }
        self.default.normalized()?;
        if self.clients.len() > 256 {
            return Err(PolicyError::invalid("too many client policy scopes"));
        }
        for (key, scope) in &self.clients {
            validate_client_key(key)?;
            scope.normalized()?;
        }
        Ok(())
    }
}

fn validate_client_key(key: &str) -> Result<(), PolicyError> {
    if key.is_empty() || key.len() > 128 {
        return Err(PolicyError::invalid(
            "client_key must be 1..=128 characters",
        ));
    }
    if !key
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.'))
    {
        return Err(PolicyError::invalid(
            "client_key must be an identifier (letters, digits, `:`, `_`, `-`, `.`)",
        ));
    }
    Ok(())
}

/// One policy refusal: a closed code, an HTTP status and (for conflicts) the current revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PolicyError {
    pub(crate) status: u16,
    pub(crate) code: &'static str,
    pub(crate) message: String,
    pub(crate) revision: Option<u64>,
}

impl PolicyError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_policy",
            message: message.into(),
            revision: None,
        }
    }

    fn conflict(current: u64) -> Self {
        Self {
            status: 409,
            code: "policy_conflict",
            message: "the policy changed since it was read".to_owned(),
            revision: Some(current),
        }
    }
}

/// The update request the policy endpoint parses (absent fields keep their current value).
#[derive(Clone, Debug, Default)]
pub(crate) struct PolicyUpdate {
    /// `None` edits the default scope; `Some(key)` edits that credential's scope.
    pub(crate) client_key: Option<String>,
    pub(crate) ask_tools: Option<Vec<String>>,
    pub(crate) browser_actions: Option<BrowserActionPolicy>,
    pub(crate) expected_revision: Option<u64>,
}

/// A validated, CAS-checked candidate update, ready to be audited and then committed.
#[derive(Clone, Debug)]
pub(crate) struct PlannedUpdate {
    /// The complete new file document (revision incremented).
    pub(crate) file: PolicyFile,
    /// The scope key that changed (`None` = default).
    pub(crate) client_key: Option<String>,
    /// The resulting effective scope for the edited key.
    pub(crate) scope: PolicyScope,
    /// The revision the caller's read saw (or the store's current revision when absent).
    pub(crate) previous_revision: u64,
}

/// The policy document as the page reads it (file + limits + labels).
struct PolicyInner {
    file: PolicyFile,
    labels: BTreeMap<String, String>,
}

/// The device-local policy store.
pub(crate) struct PolicyStore {
    path: PathBuf,
    inner: Mutex<PolicyInner>,
    /// Serializes policy updates from plan through commit and audit, so a CAS re-check and the
    /// audit row can never describe a revision another update just replaced.
    update_gate: tokio::sync::Mutex<()>,
}

impl PolicyStore {
    /// Load `<data>/approval-policy.json`; a missing file is the automatic defaults (revision 1);
    /// a corrupt or unreadable file logs and falls back to a conservative asking scope (never
    /// less asking than the defaults).
    pub(crate) fn load(data: &Path) -> Self {
        let path = data.join(POLICY_FILE);
        let file = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<PolicyFile>(&bytes) {
                Ok(file) => match file.validate() {
                    Ok(()) => file,
                    Err(error) => {
                        eprintln!(
                            "summrise-device: approval policy at {} is invalid ({error:?}); \
                             falling back to the default policy",
                            path.display()
                        );
                        PolicyFile::corrupt_fallback()
                    }
                },
                Err(error) => {
                    eprintln!(
                        "summrise-device: approval policy at {} is unreadable ({error}); \
                         falling back to the default policy",
                        path.display()
                    );
                    PolicyFile::corrupt_fallback()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => PolicyFile::defaults(),
            Err(error) => {
                eprintln!(
                    "summrise-device: approval policy at {} could not be read ({error}); \
                     falling back to the default policy",
                    path.display()
                );
                PolicyFile::corrupt_fallback()
            }
        };
        Self {
            path,
            inner: Mutex::new(PolicyInner {
                file,
                labels: BTreeMap::new(),
            }),
            update_gate: tokio::sync::Mutex::new(()),
        }
    }

    /// Hold the update gate for one policy update (plan → commit → audit). Only the local policy
    /// route takes it; readers keep reading the last committed document.
    pub(crate) async fn update_guard(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.update_gate.lock().await
    }

    /// The full committed document, as a rollback snapshot for a failed post-commit audit.
    pub(crate) fn file_snapshot(&self) -> PolicyFile {
        self.lock().file.clone()
    }

    /// Put back a previously committed document when the audit row for a just-committed update
    /// could not be written. Atomic like `commit`; the caller holds the update gate.
    pub(crate) fn restore(&self, file: PolicyFile) -> Result<(), PolicyError> {
        let mut inner = self.lock();
        let bytes = serde_json::to_vec_pretty(&file).map_err(|error| {
            PolicyError::invalid(format!("policy could not be serialized: {error}"))
        })?;
        write_atomic(&self.path, &bytes).map_err(|error| PolicyError {
            status: 500,
            code: "policy_write_failed",
            message: format!("the approval policy could not be restored: {error}"),
            revision: None,
        })?;
        inner.file = file;
        Ok(())
    }

    /// The current revision.
    pub(crate) fn revision(&self) -> u64 {
        self.lock().file.revision
    }

    /// The effective scope for one verified credential key (unlisted keys use the default).
    pub(crate) fn effective(&self, client_key: &str) -> PolicyScope {
        let inner = self.lock();
        inner
            .file
            .clients
            .get(client_key)
            .cloned()
            .unwrap_or_else(|| inner.file.default.clone())
    }

    /// Record the last-seen display label of one credential key (bounded, display only).
    pub(crate) fn note_label(&self, client_key: &str, label: &str) {
        if label.is_empty() || client_key.is_empty() {
            return;
        }
        let label: String = label.chars().filter(|c| !c.is_control()).take(64).collect();
        if label.is_empty() {
            return;
        }
        let mut inner = self.lock();
        if inner.labels.len() >= 64 && !inner.labels.contains_key(client_key) {
            return;
        }
        inner.labels.insert(client_key.to_owned(), label);
    }

    /// The `GET /api/local/approvals/policy` document.
    pub(crate) fn view(&self) -> Value {
        let inner = self.lock();
        let mut clients = serde_json::Map::new();
        for key in inner
            .file
            .clients
            .keys()
            .chain(inner.labels.keys())
            .collect::<std::collections::BTreeSet<_>>()
        {
            let scope = inner
                .file
                .clients
                .get(key)
                .cloned()
                .unwrap_or_else(|| inner.file.default.clone());
            let mut entry = json!({
                "ask_tools": scope.ask_tools,
                "browser_actions": scope.browser_actions.as_str(),
            });
            if let Some(label) = inner.labels.get(key) {
                entry["label"] = json!(label);
            }
            clients.insert(key.clone(), entry);
        }
        // The default scope is always listed; a label for `install` shown beside it is the one
        // credential the default most often applies to.
        json!({
            "v": 1,
            "revision": inner.file.revision,
            "updated_at_ms": inner.file.updated_at_ms,
            "default": {
                "ask_tools": inner.file.default.ask_tools,
                "browser_actions": inner.file.default.browser_actions.as_str(),
            },
            "clients": clients,
            "limits": limits_json(),
        })
    }

    /// Validate and CAS-check an update without changing anything. Answers the complete candidate
    /// document so the caller can audit it before committing.
    pub(crate) fn plan_update(&self, update: &PolicyUpdate) -> Result<PlannedUpdate, PolicyError> {
        let inner = self.lock();
        let current = &inner.file;
        if let Some(expected) = update.expected_revision {
            if expected != current.revision {
                return Err(PolicyError::conflict(current.revision));
            }
        }
        if let Some(key) = &update.client_key {
            validate_client_key(key)?;
        }
        let base = match &update.client_key {
            Some(key) => current
                .clients
                .get(key)
                .cloned()
                .unwrap_or_else(|| current.default.clone()),
            None => current.default.clone(),
        };
        let candidate = PolicyScope {
            ask_tools: match &update.ask_tools {
                Some(tools) => tools.clone(),
                None => base.ask_tools.clone(),
            },
            browser_actions: update.browser_actions.unwrap_or(base.browser_actions),
        };
        let scope = candidate.normalized()?;
        let mut file = current.clone();
        file.revision = current
            .revision
            .checked_add(1)
            .filter(|revision| *revision <= MAX_REVISION)
            .ok_or_else(|| PolicyError::invalid("policy revision out of range"))?;
        // The timestamp is filled at commit; a candidate carries the caller's clock value.
        match &update.client_key {
            Some(key) => {
                file.clients.insert(key.clone(), scope.clone());
            }
            None => file.default = scope.clone(),
        }
        Ok(PlannedUpdate {
            file,
            client_key: update.client_key.clone(),
            scope,
            previous_revision: current.revision,
        })
    }

    /// Commit a planned update: re-check the revision under the lock, write the file atomically
    /// (owner-only, temp + rename) and only then swap the in-memory document. Answers the new view.
    pub(crate) fn commit(
        &self,
        mut planned: PlannedUpdate,
        now_ms: i64,
    ) -> Result<Value, PolicyError> {
        let mut inner = self.lock();
        let current = inner.file.revision;
        if current != planned.previous_revision {
            return Err(PolicyError::conflict(current));
        }
        planned.file.updated_at_ms = now_ms;
        planned.file.validate()?;
        let bytes = serde_json::to_vec_pretty(&planned.file).map_err(|error| {
            PolicyError::invalid(format!("policy could not be serialized: {error}"))
        })?;
        write_atomic(&self.path, &bytes).map_err(|error| PolicyError {
            status: 500,
            code: "policy_write_failed",
            message: format!("the approval policy could not be saved: {error}"),
            revision: None,
        })?;
        inner.file = planned.file;
        drop(inner);
        Ok(self.view())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PolicyInner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// Shared approval limits reported beside the policy and pending list.
pub(crate) fn limits_json() -> Value {
    json!({
        "max_pending": crate::operator::approval::MAX_PENDING,
        "max_pending_per_holder": crate::operator::approval::MAX_PENDING_PER_HOLDER,
        "max_pending_per_task": crate::operator::approval::MAX_PENDING_PER_TASK,
        "ttl_max_ms": crate::operator::approval::TTL_MAX_MS,
    })
}

/// What the policy asks for one AI call whose authorization did not deny it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PolicyAction {
    Allow,
    Ask,
}

/// Apply the policy to one tool the authorization gate allowed or asked about.
///
/// Order: read-only never asks; an explicit `ask_tools` entry asks (even for a browser action, so
/// adding one to the list has an effect); a browser action follows the credential's
/// `browser_actions` (`allow`, `ask`, or `inherit` = the authorization result); every other tool
/// follows the authorization result.
pub(crate) fn policy_action(tool: &str, scope: &PolicyScope, authorize_ask: bool) -> PolicyAction {
    if is_read_only(tool) {
        return PolicyAction::Allow;
    }
    if scope.ask_tools.iter().any(|listed| listed == tool) {
        return PolicyAction::Ask;
    }
    if is_browser_action(tool) {
        return match scope.browser_actions {
            BrowserActionPolicy::Allow => PolicyAction::Allow,
            BrowserActionPolicy::Ask => PolicyAction::Ask,
            BrowserActionPolicy::Inherit => {
                if authorize_ask {
                    PolicyAction::Ask
                } else {
                    PolicyAction::Allow
                }
            }
        };
    }
    if authorize_ask {
        PolicyAction::Ask
    } else {
        PolicyAction::Allow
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

/// The `server` JSON payload for one policy update audit row / event.
pub(crate) fn policy_updated_payload(
    revision: u64,
    updated_at_ms: i64,
    client_key: Option<&str>,
    scope: &PolicyScope,
) -> Value {
    json!({
        "revision": revision,
        "updated_at_ms": updated_at_ms,
        "client_key": client_key,
        "ask_tools": scope.ask_tools,
        "browser_actions": scope.browser_actions.as_str(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(label: &str) -> crate::test_support::TempDir {
        crate::test_support::TempDir::new(label)
    }

    #[test]
    fn the_default_policy_is_auto_and_allows_browser_actions() {
        let store = PolicyStore::load(&dir("policy-default"));
        assert_eq!(store.revision(), 1);
        let view = store.view();
        assert_eq!(view["v"], 1);
        assert_eq!(view["revision"], 1);
        assert_eq!(view["updated_at_ms"], 0);
        assert_eq!(
            view["default"]["ask_tools"],
            serde_json::json!(DEFAULT_ASK_TOOLS)
        );
        assert_eq!(view["default"]["browser_actions"], "allow");
        assert_eq!(view["clients"], serde_json::json!({}));
        assert_eq!(view["limits"]["max_pending"], 32);
        assert_eq!(view["limits"]["ttl_max_ms"], 60_000);
        assert_eq!(view["default"]["ask_tools"], serde_json::json!([]));
        assert!(store.effective("install").ask_tools.is_empty());
        // The former default ask list is now automatic under the default policy.
        for tool in [
            "terminal.write",
            "runs.exec",
            "files.write",
            "files.mkdir",
            "host.restart",
        ] {
            assert!(
                !store
                    .effective("install")
                    .ask_tools
                    .contains(&tool.to_owned()),
                "{tool} runs automatically under the default policy"
            );
        }
        assert_eq!(store.effective("token:any"), PolicyScope::default());
    }

    #[test]
    fn policy_decision_orders_read_only_ask_list_browser_class_and_authorize() {
        let default = PolicyScope::default();
        // Read-only never asks, even if authorize would have asked.
        for tool in READ_ONLY_TOOLS {
            assert_eq!(
                policy_action(tool, &default, true),
                PolicyAction::Allow,
                "{tool}"
            );
        }
        // Automation default: terminal/files/runs/browser and the rest are allowed; only an
        // explicit configured ask_tools entry makes a non-read-only tool ask.
        for tool in [
            "terminal.write",
            "runs.exec",
            "files.write",
            "files.mkdir",
            "host.restart",
        ] {
            assert_eq!(
                policy_action(tool, &default, false),
                PolicyAction::Allow,
                "{tool}"
            );
            let mut explicit = default.clone();
            explicit.ask_tools.push(tool.to_owned());
            assert_eq!(
                policy_action(tool, &explicit, false),
                PolicyAction::Ask,
                "{tool} configured ask still asks"
            );
        }
        // Browser actions: default allow lifts an authorize Ask; `ask` asks even when authorize
        // allowed; `inherit` follows authorize.
        for tool in BROWSER_ACTIONS {
            assert_eq!(policy_action(tool, &default, true), PolicyAction::Allow);
            let mut ask = default.clone();
            ask.browser_actions = BrowserActionPolicy::Ask;
            assert_eq!(policy_action(tool, &ask, false), PolicyAction::Ask);
            let mut inherit = default.clone();
            inherit.browser_actions = BrowserActionPolicy::Inherit;
            assert_eq!(policy_action(tool, &inherit, true), PolicyAction::Ask);
            assert_eq!(policy_action(tool, &inherit, false), PolicyAction::Allow);
            // An explicit ask_tools entry wins over the browser class.
            let mut explicit = default.clone();
            explicit.ask_tools.push((*tool).to_owned());
            assert_eq!(policy_action(tool, &explicit, false), PolicyAction::Ask);
        }
        // Any other tool follows authorize.
        assert_eq!(
            policy_action("terminal.create", &default, false),
            PolicyAction::Allow
        );
        assert_eq!(
            policy_action("terminal.create", &default, true),
            PolicyAction::Ask
        );
    }

    #[test]
    fn validation_rejects_read_only_unknown_and_oversized_ask_lists() {
        let store = PolicyStore::load(&dir("policy-validate"));
        let read_only = PolicyUpdate {
            ask_tools: Some(vec!["files.read".to_owned()]),
            ..Default::default()
        };
        let error = store.plan_update(&read_only).unwrap_err();
        assert_eq!((error.status, error.code), (400, "invalid_policy"));
        assert!(error.message.contains("read-only"), "{}", error.message);

        let unknown = PolicyUpdate {
            ask_tools: Some(vec!["not.a.tool".to_owned()]),
            ..Default::default()
        };
        let error = store.plan_update(&unknown).unwrap_err();
        assert_eq!(error.code, "invalid_policy");
        assert!(error.message.contains("not.a.tool"), "{}", error.message);

        let too_many = PolicyUpdate {
            ask_tools: Some(
                (0..=MAX_ASK_TOOLS)
                    .map(|index| format!("terminal.write{}", index % 2))
                    .collect(),
            ),
            ..Default::default()
        };
        let error = store.plan_update(&too_many).unwrap_err();
        assert_eq!(error.code, "invalid_policy");

        let bad_key = PolicyUpdate {
            client_key: Some("bad key!".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            store.plan_update(&bad_key).unwrap_err().code,
            "invalid_policy"
        );
    }

    #[test]
    fn a_update_round_trips_through_the_file_with_revision_cas_and_owner_only_mode() {
        let dir = dir("policy-cas");
        let store = PolicyStore::load(dir.as_ref());
        let update = PolicyUpdate {
            client_key: Some("install".to_owned()),
            ask_tools: Some(vec![
                "host.restart".to_owned(),
                "runs.exec".to_owned(),
                "terminal.write".to_owned(),
            ]),
            browser_actions: Some(BrowserActionPolicy::Ask),
            expected_revision: Some(1),
        };
        let planned = store.plan_update(&update).expect("valid update");
        assert_eq!(planned.file.revision, 2);
        assert_eq!(planned.previous_revision, 1);
        let view = store.commit(planned, 12_345).expect("commit");
        assert_eq!(view["revision"], 2);
        assert_eq!(view["updated_at_ms"], 12_345);
        assert_eq!(
            view["clients"]["install"]["ask_tools"],
            serde_json::json!(["host.restart", "runs.exec", "terminal.write"])
        );
        assert_eq!(view["clients"]["install"]["browser_actions"], "ask");
        // The default scope is untouched by a client-key update.
        assert_eq!(
            view["default"]["ask_tools"],
            serde_json::json!(DEFAULT_ASK_TOOLS)
        );

        // A reload from disk answers the same document.
        let reloaded = PolicyStore::load(dir.as_ref());
        assert_eq!(reloaded.revision(), 2);
        assert_eq!(
            reloaded.effective("install").browser_actions,
            BrowserActionPolicy::Ask
        );
        assert_eq!(reloaded.effective("token:other"), PolicyScope::default());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(dir.join(POLICY_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the policy file is owner-only");
        }

        // A stale expected revision is refused with the current revision and changes nothing.
        let stale = PolicyUpdate {
            ask_tools: Some(vec!["files.write".to_owned()]),
            expected_revision: Some(1),
            ..Default::default()
        };
        let error = store.plan_update(&stale).unwrap_err();
        assert_eq!(error.status, 409);
        assert_eq!(error.code, "policy_conflict");
        assert_eq!(error.revision, Some(2));
        assert_eq!(store.revision(), 2);
        assert_eq!(store.effective("install").ask_tools.len(), 3);

        // A default-scope update needs no client key and keeps client scopes.
        let default_update = PolicyUpdate {
            ask_tools: Some(vec!["files.write".to_owned()]),
            expected_revision: Some(2),
            ..Default::default()
        };
        let planned = store
            .plan_update(&default_update)
            .expect("valid default update");
        let view = store.commit(planned, 13_000).expect("commit");
        assert_eq!(view["revision"], 3);
        assert_eq!(
            view["default"]["ask_tools"],
            serde_json::json!(["files.write"])
        );
        assert_eq!(
            view["clients"]["install"]["ask_tools"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn a_stale_commit_after_a_racing_plan_is_refused_without_writing() {
        let dir = dir("policy-commit-race");
        let store = PolicyStore::load(dir.as_ref());
        let first = store
            .plan_update(&PolicyUpdate {
                ask_tools: Some(vec!["files.write".to_owned()]),
                ..Default::default()
            })
            .unwrap();
        let second = store
            .plan_update(&PolicyUpdate {
                ask_tools: Some(vec!["runs.exec".to_owned()]),
                ..Default::default()
            })
            .unwrap();
        store.commit(first, 1).expect("first commit wins");
        let error = store.commit(second, 2).unwrap_err();
        assert_eq!((error.status, error.code), (409, "policy_conflict"));
        assert_eq!(error.revision, Some(2));
        assert_eq!(store.revision(), 2);
        assert_eq!(store.effective("install").ask_tools, vec!["files.write"]);
    }

    #[test]
    fn a_corrupt_or_invalid_policy_file_falls_back_to_asking() {
        let dir = dir("policy-corrupt");
        let fallback = PolicyScope {
            ask_tools: CORRUPT_FALLBACK_ASK_TOOLS
                .iter()
                .map(|tool| (*tool).to_owned())
                .collect::<Vec<_>>()
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
            browser_actions: BrowserActionPolicy::Ask,
        };
        std::fs::write(dir.join(POLICY_FILE), b"{not json").unwrap();
        let store = PolicyStore::load(dir.as_ref());
        assert_eq!(store.revision(), 1);
        assert_eq!(store.effective("install"), fallback);

        // Valid JSON with a read-only tool in ask_tools is invalid and falls back too.
        std::fs::write(
            dir.join(POLICY_FILE),
            br#"{"v":1,"revision":9,"updated_at_ms":5,"default":{"ask_tools":["files.read"],"browser_actions":"allow"},"clients":{}}"#,
        )
        .unwrap();
        let store = PolicyStore::load(dir.as_ref());
        assert_eq!(store.revision(), 1);
        assert_eq!(store.effective("install"), fallback);

        // A wrong version or unknown key is corrupt as well.
        std::fs::write(
            dir.join(POLICY_FILE),
            br#"{"v":2,"revision":9,"updated_at_ms":5,"default":{"ask_tools":[],"browser_actions":"allow"},"clients":{}}"#,
        )
        .unwrap();
        assert_eq!(PolicyStore::load(dir.as_ref()).revision(), 1);
        std::fs::write(
            dir.join(POLICY_FILE),
            br#"{"v":1,"revision":9,"updated_at_ms":5,"default":{"ask_tools":[],"browser_actions":"allow"},"clients":{},"extra":1}"#,
        )
        .unwrap();
        assert_eq!(PolicyStore::load(dir.as_ref()).revision(), 1);
    }

    #[test]
    fn labels_are_display_only_bounded_and_not_policy_keys() {
        let store = PolicyStore::load(&dir("policy-labels"));
        store.note_label("install", "DeepSeek Harness 0.4.0");
        let view = store.view();
        assert_eq!(
            view["clients"]["install"]["label"],
            "DeepSeek Harness 0.4.0"
        );
        // A label never changes the effective policy: the unlisted key still follows the default.
        assert_eq!(
            view["clients"]["install"]["ask_tools"],
            serde_json::json!(DEFAULT_ASK_TOOLS)
        );
        assert_eq!(store.effective("install"), PolicyScope::default());
        assert_eq!(store.revision(), 1, "labels are not a policy change");
    }
}
