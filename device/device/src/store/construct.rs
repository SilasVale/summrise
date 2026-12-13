//! How a store is constructed and how an initial document is formed: the launcher pointers, the
//! baseline facts, and the start-of-process refreshes that record this boot in the document.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use summrise_core::manifest::Version;
use summrise_core::{
    Baseline, Install, LastVerdict, Service, ServiceState, State, Update, UpdateOutcome,
    UpdatePhase, VerdictOutcome, SCHEMA_VERSION,
};

use crate::config::Release;
use crate::update::ReasonKind;

use super::{
    append_update_event, now_rfc3339, Store, UpdateEvent, UpdateEventName, UpdateEventOutcome,
    BASELINE_EXE, CURRENT_POINTER, STATE_FILE, VERSIONS_DIR,
};

/// One launcher pointer line, as it exists on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PointerVersion {
    /// The pointer file is absent: a pre-versioned (flat) install.
    Missing,
    /// A usable version name, with the optional `versions/` prefix removed.
    Version(String),
    /// The pointer exists but names no usable version: the install cannot be located from it.
    Unusable,
}

/// Read one launcher pointer (`current.txt` / `previous.txt`), matching the launcher's own parsing:
/// one line, optionally spelled `versions/<name>` or `versions\\<name>` (`launch/src/lib.rs`).
pub(crate) fn read_pointer(install: &Path, file: &str) -> PointerVersion {
    let text = match fs::read_to_string(install.join(file)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return PointerVersion::Missing,
        Err(_) => return PointerVersion::Unusable,
    };
    let line = text.trim();
    if line.is_empty() || line.chars().any(|c| c == '\n' || c == '\r') {
        return PointerVersion::Unusable;
    }
    // Only the last component of the layout's spelling is a version name.
    let name = match line.get(..VERSIONS_DIR.len()) {
        Some(head) if head.eq_ignore_ascii_case(VERSIONS_DIR) => {
            let rest = &line[VERSIONS_DIR.len()..];
            rest.strip_prefix('/')
                .or_else(|| rest.strip_prefix('\\'))
                .unwrap_or(rest)
        }
        _ => line,
    };
    let name = name.trim_start_matches(['/', '\\']);
    if name.is_empty() || name == "." || name == ".." || name.chars().any(|c| c == '/' || c == '\\')
    {
        return PointerVersion::Unusable;
    }
    PointerVersion::Version(name.to_owned())
}

/// The exe a versioned install actually boots: `<install>/versions/<current.txt>/<exe>`.
///
/// `legacy` is the pre-versioned `<install>/baseline/current/<exe>` path, used only when there is
/// no pointer. A pointer that exists but is unusable resolves to a path that cannot name a file, so
/// a missing version is reported as a missing file rather than silently matched against a stale
/// legacy baseline binary.
pub fn baseline_exe_for(install: &Path, legacy: &Path) -> PathBuf {
    match read_pointer(install, CURRENT_POINTER) {
        PointerVersion::Version(version) => {
            install.join(VERSIONS_DIR).join(version).join(BASELINE_EXE)
        }
        PointerVersion::Missing => legacy.to_path_buf(),
        PointerVersion::Unusable => install.join(VERSIONS_DIR),
    }
}

impl Store {
    /// A store for the device installed at `install`, writing under `data`, started as `release`.
    pub fn new(install: impl Into<PathBuf>, data: impl Into<PathBuf>, release: Release) -> Self {
        Self {
            install: install.into(),
            data: data.into(),
            release,
        }
    }

    /// `<data>/state.json`.
    pub fn state_path(&self) -> PathBuf {
        self.data.join(STATE_FILE)
    }

    /// The data directory this store writes under.
    pub fn data_dir(&self) -> &Path {
        &self.data
    }

    /// The install root the launcher owns.
    pub fn install_dir(&self) -> &Path {
        &self.install
    }

    /// The exe the launcher boots: `<install>/versions/<current.txt>/summrise-device.exe` for a
    /// versioned install, or the legacy `<install>/baseline/current/summrise-device.exe` when there
    /// is no pointer (a pre-versioned flat install).
    pub fn baseline_exe_path(&self) -> PathBuf {
        let legacy = self
            .install
            .join("baseline")
            .join("current")
            .join(BASELINE_EXE);
        baseline_exe_for(&self.install, &legacy)
    }

    /// Whether a state file exists yet.
    pub fn exists(&self) -> bool {
        self.state_path().exists()
    }

    /// Move a state document this build cannot read aside, keeping the bytes as evidence.
    ///
    /// The state is a cache of identity the install can rebuild, so a torn document must not leave a
    /// device degraded until an operator deletes a file. The bytes are kept next to the state as
    /// `state.json.bad` — an earlier `.bad` is replaced, because it is evidence for a previous start.
    pub fn quarantine_state(&self) -> Option<PathBuf> {
        let path = self.state_path();
        let mut name = path.as_os_str().to_owned();
        name.push(".bad");
        let quarantined = PathBuf::from(name);
        let _ = fs::remove_file(&quarantined);
        match fs::rename(&path, &quarantined) {
            Ok(()) => Some(quarantined),
            Err(error) => {
                eprintln!(
                    "summrise-device: could not quarantine {} ({error})",
                    path.display()
                );
                None
            }
        }
    }

    /// The document a device with no state file starts from.
    ///
    /// The release facts are the launcher's argv (fix design F6): `install.version`, the channel and
    /// the baseline pair are the release this process is actually running, not this build's
    /// compile-time version. A standalone development start falls back to the crate version with an
    /// empty digest and the stable channel, which is the only honest answer when no signed pair was
    /// verified and nothing opted into canary.
    pub fn initial(&self) -> State {
        let started_at = now_rfc3339();
        State {
            schema: SCHEMA_VERSION,
            install: Install {
                dir: self.install.display().to_string(),
                version: self.release.version.clone(),
                channel: self.release.channel.clone(),
            },
            baseline: self.baseline_facts(),
            service: Service {
                state: ServiceState::Running,
                pid: std::process::id(),
                started_at: started_at.clone(),
            },
            last_verdict: LastVerdict {
                ts: started_at,
                outcome: VerdictOutcome::Ok,
                detail: format!("started {}", self.release.version),
            },
            sessions: Vec::new(),
            update: Update {
                phase: UpdatePhase::Idle,
                to: None,
                outcome: None,
                last_result_at_ms: None,
                last_check: None,
            },
            rolled_back: Vec::new(),
            repair_offset: 0,
        }
    }

    /// Record this process's start in `state`, keeping every other fact.
    ///
    /// The pid and the timestamp are liveness, not identity: a restart must replace them or the
    /// document keeps describing the previous run. The release facts are identity: a restart under a
    /// new release must replace the version, channel, baseline and verdict too, or `state.json` keeps
    /// naming a binary (and a channel) that is no longer on disk.
    ///
    /// **A LOCATION IS NOT A RELEASE CLAIM.** The measured 2.0.10 document still named
    /// `C:\SummriseInstall`, a tree that does not exist, because only `initial()` ever wrote
    /// `install.dir`; every later start refreshed the release facts and left the location as the
    /// first document found it. The directory is where this process runs, so a claimed start records
    /// it beside the release it claims.
    pub fn refresh_start(&self, state: &mut State) {
        state.install.dir = self.install.display().to_string();
        state.install.version = self.release.version.clone();
        state.install.channel = self.release.channel.clone();
        state.baseline = self.baseline_facts();
        state.last_verdict = LastVerdict {
            ts: now_rfc3339(),
            outcome: VerdictOutcome::Ok,
            detail: format!("started {}", self.release.version),
        };
        state.service.state = ServiceState::Running;
        state.service.pid = std::process::id();
        state.service.started_at = now_rfc3339();
    }

    /// Record the apply this start proves: the release it claims differs from the version the
    /// document named before it started.
    ///
    /// **THE VERSIONED HANDOFF WRITES NO SWAP RESULT.** `--install-version` and `--apply` move
    /// `current.txt` and restart the owner; there is no `swap.result.json` for `apply_swap_result`
    /// to fold in, so the document kept naming the last answer a supervisor happened to write —
    /// measured on 0.3.289 devices as `applied to 0.3.273` two days and six starts behind. The
    /// start itself is the evidence: the launcher boots the release the pointer names, so a claimed
    /// release different from the previous document's version was applied between the two starts.
    ///
    /// The moment is the boot's own (`started_at_ms`, the same value the restart journal records),
    /// not a guessed apply time. Returns whether the document changed.
    pub fn record_version_change(
        &self,
        state: &mut State,
        previous_version: &str,
        started_at_ms: u64,
    ) -> bool {
        if state.install.version == previous_version {
            return false;
        }
        // **A DOWNGRADE IS NOT AN APPLIED UPDATE.** Two failed starts roll `current.txt` back to the
        // previous version; the state still names the candidate (it wrote its own start before it
        // died). Recording the restored, older version as applied would turn a rollback into a
        // success. A version this build cannot parse is no evidence either: leave the document.
        let (Ok(previous), Ok(running)) = (
            Version::parse(previous_version),
            Version::parse(&state.install.version),
        ) else {
            return false;
        };
        if running <= previous {
            return false;
        }
        // **AN EXACT ANSWER WINS OVER THE INFERENCE.** `apply_swap_result` has already folded a
        // result for this start. When it names the running version as applied, its moment is the
        // supervisor's own apply time and is the record; replacing it with the later boot would
        // invent a second, wrong time. A result that names a DIFFERENT (older) version is history
        // and does not stop this start's version change from being recorded.
        if state.update.to.as_deref() == Some(state.install.version.as_str())
            && state.update.outcome == Some(UpdateOutcome::Applied)
            && state.update.last_result_at_ms.is_some()
        {
            return false;
        }
        let last_check = state.update.last_check;
        state.update = Update {
            phase: UpdatePhase::Idle,
            to: Some(state.install.version.clone()),
            outcome: Some(UpdateOutcome::Applied),
            last_result_at_ms: Some(started_at_ms),
            last_check,
        };
        // The boot is the evidence, so the boot's own time is the event's time. There is no digest
        // measurement on this path: inventing one from the sidecar would claim a check that did not
        // happen here.
        append_update_event(
            &self.data,
            &UpdateEvent {
                name: UpdateEventName::Applied,
                ts_ms: started_at_ms,
                from: Some(previous_version),
                to: Some(&state.install.version),
                sha256: None,
                outcome: UpdateEventOutcome::Applied,
                reason_kind: ReasonKind::None,
            },
        );
        true
    }

    /// Record this process's start without claiming a release: liveness and the verdict only.
    ///
    /// A process started without `--release-version` claims no release pair — it is a development
    /// run, not the supervised app. It must not overwrite the identity facts the launcher recorded:
    /// doing so rewrote `state.json` to the crate version with an empty digest, and the next
    /// scheduled update then judged a release against a version the device does not run. The
    /// document keeps its install version, channel and baseline; only the facts about *this process*
    /// change.
    ///
    /// **A LOCATION IS NOT A RELEASE CLAIM.** The directory is where this process runs, so an
    /// unclaimed start records it too: the measured 2.0.10 document still named
    /// `C:\SummriseInstall` because only `initial()` ever wrote it.
    pub fn refresh_liveness(&self, state: &mut State) {
        state.install.dir = self.install.display().to_string();
        state.last_verdict = LastVerdict {
            ts: now_rfc3339(),
            outcome: VerdictOutcome::Ok,
            detail: format!("started {} (unclaimed start)", state.install.version),
        };
        state.service.state = ServiceState::Running;
        state.service.pid = std::process::id();
        state.service.started_at = now_rfc3339();
    }

    /// The baseline facts the current release claims: version and digest from the argv, and the
    /// generation path the launcher owns.
    fn baseline_facts(&self) -> Baseline {
        Baseline {
            version: self.release.version.clone(),
            sha256: self.release.sha256.clone(),
            exe: self.baseline_exe_path().display().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::store_in;
    use super::*;

    use crate::test_support::TempDir;

    use summrise_core::{SessionKind, SessionRow, SessionState};
    use summrise_release::Channel;

    fn release(version: &str, sha256: &str) -> Release {
        release_on(Channel::Stable, version, sha256)
    }

    fn release_on(channel: Channel, version: &str, sha256: &str) -> Release {
        Release {
            version: version.to_owned(),
            sha256: sha256.to_owned(),
            channel: channel.as_str().to_owned(),
        }
    }

    #[test]
    fn an_absent_file_loads_the_initial_document() {
        let dir = TempDir::new("absent");
        let (store, _) = store_in(&dir);

        let state = store.load().expect("an absent file is not an error");

        assert_eq!(state.schema, SCHEMA_VERSION);
        assert_eq!(state.install.dir, dir.join("install").display().to_string());
        assert_eq!(state.install.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(state.install.channel, "stable");
        assert_eq!(
            state.baseline.version,
            env!("CARGO_PKG_VERSION"),
            "a standalone start's release is this build's version"
        );
        assert_eq!(
            state.baseline.sha256, "",
            "a standalone start has no verified baseline digest"
        );
        assert_eq!(
            state.baseline.exe,
            store.baseline_exe_path().display().to_string()
        );
        assert_eq!(state.service.state, ServiceState::Running);
        assert_eq!(state.service.pid, std::process::id());
        assert!(
            state.service.started_at.ends_with('Z'),
            "the document's timestamp is UTC: {}",
            state.service.started_at
        );
        assert_eq!(state.last_verdict.outcome, VerdictOutcome::Ok);
        assert_eq!(
            state.last_verdict.detail,
            format!("started {}", env!("CARGO_PKG_VERSION"))
        );
        assert!(state.sessions.is_empty());
        assert_eq!(state.update.phase, UpdatePhase::Idle);
        assert_eq!(state.update.to, None);
    }

    #[test]
    fn a_start_writes_the_release_facts_the_launcher_passed() {
        let dir = TempDir::new("release-facts");
        let data = dir.join("data");
        let store = Store::new(
            dir.join("install"),
            &data,
            release("2.0.3", "b1946ac92492d2347c6235b4d2611184"),
        );

        let state = store.initial();
        assert_ne!(state.install.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(state.install.version, "2.0.3");
        assert_eq!(state.baseline.version, "2.0.3");
        assert_eq!(state.baseline.sha256, "b1946ac92492d2347c6235b4d2611184");
        assert_eq!(
            state.baseline.exe,
            store.baseline_exe_path().display().to_string()
        );
        assert_eq!(state.last_verdict.detail, "started 2.0.3");

        // A restart under a new release must replace the old release facts, not preserve them.
        let mut stale = state;
        stale.install.version = "0.1.0".to_owned();
        stale.baseline.version = "0.1.0".to_owned();
        stale.baseline.sha256 = "00".repeat(32);
        stale.last_verdict.outcome = VerdictOutcome::NeedsAttention;
        stale.sessions = vec![SessionRow {
            id: "session-1".to_owned(),
            kind: SessionKind::Pty,
            state: SessionState::Attached,
        }];

        store.refresh_start(&mut stale);

        assert_eq!(stale.install.version, "2.0.3");
        assert_eq!(stale.baseline.version, "2.0.3");
        assert_eq!(stale.baseline.sha256, "b1946ac92492d2347c6235b4d2611184");
        assert_eq!(stale.last_verdict.detail, "started 2.0.3");
        assert_eq!(stale.last_verdict.outcome, VerdictOutcome::Ok);
        assert_eq!(
            stale.sessions.len(),
            1,
            "release facts are refreshed; sessions are the document's other writer-free facts"
        );
        assert_eq!(stale.service.pid, std::process::id());
    }

    /// The recorded baseline path must name the release the pointer boots. On a versioned install
    /// the legacy `baseline/current` exe is stale, so writing it into state makes every later hash
    /// disagree with the refreshed digest.
    #[test]
    fn the_baseline_exe_follows_the_current_version_pointer() {
        let dir = TempDir::new("baseline-pointer");
        let install = dir.join("install");
        let version_dir = install.join("versions").join("2.0.42");
        std::fs::create_dir_all(&version_dir).expect("the version dir is creatable");
        let versioned = version_dir.join(BASELINE_EXE);
        std::fs::write(&versioned, b"the booted build").expect("the exe is writable");
        let legacy = install.join("baseline").join("current").join(BASELINE_EXE);
        std::fs::create_dir_all(legacy.parent().unwrap()).expect("the legacy dir is creatable");
        std::fs::write(&legacy, b"the stale build").expect("the stale exe is writable");
        std::fs::write(install.join("current.txt"), b"2.0.42\n").expect("the pointer is writable");

        let store = Store::new(&install, dir.join("data"), release("2.0.42", "ab"));
        assert_eq!(store.baseline_exe_path(), versioned);
        assert_eq!(
            store.initial().baseline.exe,
            versioned.display().to_string()
        );

        // A pre-versioned install has no pointer: the legacy layout is still the answer.
        let flat = TempDir::new("baseline-legacy");
        let flat_install = flat.join("install");
        let flat_store = Store::new(&flat_install, flat.join("data"), release("0.3.289", "cd"));
        assert_eq!(
            flat_store.baseline_exe_path(),
            flat_install
                .join("baseline")
                .join("current")
                .join(BASELINE_EXE)
        );
    }

    /// **THE DOCUMENT NAMES THE TREE THIS PROCESS RUNS FROM.** The measured 2.0.10 device still said
    /// `C:\SummriseInstall`, a tree that does not exist, because only `initial()` ever wrote
    /// `install.dir`; every later start refreshed the release facts and left the location alone.
    #[test]
    fn a_claimed_start_records_the_install_root_it_runs_from() {
        let dir = TempDir::new("store-claimed-install-root");
        let install_root = dir.join("Program Files").join("Summrise");
        let store = Store::new(
            &install_root,
            dir.join("data"),
            release("2.0.11", &"ab".repeat(32)),
        );
        let mut state = store.initial();
        state.install.dir = r"C:\SummriseInstall".to_owned();
        // A claim the document predates, so the version assertion below cannot pass on `initial()`.
        state.install.version = "2.0.3".to_owned();

        store.refresh_start(&mut state);

        assert_eq!(
            state.install.dir,
            install_root.display().to_string(),
            "the location is where this process runs, not the tree the first document named"
        );
        assert_eq!(state.install.version, "2.0.11");
    }

    #[test]
    fn a_canary_start_records_the_channel_the_sidecar_names() {
        let dir = TempDir::new("canary-channel");
        let store = Store::new(
            dir.join("install"),
            dir.join("data"),
            release_on(Channel::Canary, "2.0.3", "b1946ac92492d2347c6235b4d2611184"),
        );

        let state = store.initial();

        assert_eq!(
            state.install.channel, "canary",
            "a canary build must not be labelled stable in the state document"
        );
    }

    #[test]
    fn a_restart_under_a_stable_sidecar_flips_the_recorded_channel_back() {
        let dir = TempDir::new("channel-flip");
        let canary = Store::new(
            dir.join("install"),
            dir.join("data"),
            release_on(Channel::Canary, "2.0.3", "b1946ac92492d2347c6235b4d2611184"),
        );
        let mut state = canary.initial();
        assert_eq!(state.install.channel, "canary");

        let stable = Store::new(
            dir.join("install"),
            dir.join("data"),
            release("2.0.3", "b1946ac92492d2347c6235b4d2611184"),
        );
        stable.refresh_start(&mut state);

        assert_eq!(
            state.install.channel, "stable",
            "the channel is a release fact and follows the sidecar this start booted"
        );
    }

    #[test]
    fn an_unclaimed_start_keeps_the_identity_the_launcher_recorded() {
        let dir = TempDir::new("store-unclaimed-start");
        // The document the launcher's install left behind: 2.0.3 on canary.
        let recorded = Store::new(
            dir.join("install"),
            dir.join("data"),
            release("2.0.3", "b1946ac92492d2347c6235b4d2611184"),
        );
        let mut state = recorded.initial();
        state.install.channel = "canary".to_owned();
        // The measured 2.0.10 document named the retired tree; the location is not a claim.
        state.install.dir = r"C:\SummriseInstall".to_owned();
        state.service.pid = 111;
        state.service.started_at = "2026-01-01T00:00:00Z".to_owned();

        // A development run: no `--release-version`, so the standalone release claims nothing.
        let standalone = Store::new(
            dir.join("install"),
            dir.join("data"),
            crate::store::Release::standalone(),
        );
        standalone.refresh_liveness(&mut state);

        assert_eq!(state.install.version, "2.0.3", "the identity survives");
        assert_eq!(state.install.channel, "canary", "the channel survives");
        assert_eq!(
            state.baseline.sha256, "b1946ac92492d2347c6235b4d2611184",
            "the baseline digest survives: a process that claims no release cannot replace it"
        );
        assert_ne!(state.service.pid, 111, "the liveness is this process");
        assert_eq!(state.last_verdict.outcome, VerdictOutcome::Ok);
        assert_eq!(
            state.install.dir,
            dir.join("install").display().to_string(),
            "the location this process runs from is corrected even when no release is claimed"
        );
        assert!(
            state.last_verdict.detail.contains("unclaimed"),
            "the verdict says what kind of start this was: {}",
            state.last_verdict.detail
        );
    }
}
