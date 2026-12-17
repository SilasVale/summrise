//! The serve start path: [`run`] boots one serving process.
//!
//! [`run`] takes the device lock, establishes the state document and the files root, journals
//! the boot, wires the console link, the mesh link, the update checker, the helper and the
//! plugin host, and then serves until stopped. [`ensure_state`] and [`ensure_files_root`] are
//! the startup facts it owns, kept here so the tests that prove them live beside the code.

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::config::Config;
use crate::store::Store;

pub(crate) async fn run(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // The app owns `state.json`; two serving apps on one data directory would be two writers with
    // no arbitration between their read-modify-write saves. The lock is taken before the first
    // read or write and held for the whole run (dropping it closes the handle, which releases it).
    let _lock = crate::lock::DeviceLock::acquire(&config.data)?;
    let store = Store::new(&config.install, &config.data, config.release());
    // The launcher always passes the release facts; a direct start passes none and claims none.
    // **ONE BOOT MOMENT FOR THE STATE AND THE JOURNAL.** `update.lastResultAtMs` for an apply this
    // start proves (see `ensure_state`) must be the same instant the restart journal records, or the
    // console's first surface would say the answer came before the start it belongs to.
    let started_at_ms = crate::http::now_ms().max(0) as u64;
    ensure_state(&store, config.release_version.is_some(), started_at_ms)?;
    // This boot, journaled before it can serve anything: the facts carry the last few, so a console
    // can say whether a device is restarting in a loop or simply came up once this morning. A journal
    // that cannot be written is a line on stderr, not a device that refuses to start.
    let release = config.release();
    let restart = crate::restarts::Restart {
        at_ms: started_at_ms,
        version: release.version.clone(),
        sha256: release.sha256.clone(),
        channel: release.channel.clone(),
        pid: std::process::id(),
    };
    if let Err(error) = crate::restarts::record(&config.data, &restart) {
        eprintln!("summrise-device: the boot journal could not be written: {error}");
    }
    // POST-SWAP PACK GUARANTEE: a check at staging can observe `Present` while the pack is moved
    // away before the launcher swaps the binary. This start — the first one under the new version —
    // re-verifies the pinned pack once, unconditionally. An intact pack is a sha match with no
    // download; a missing pack is re-fetched from the pin. Either way the outcome is appended to
    // events.jsonl, so the swap's delivery decision is auditable even when stderr is not kept.
    // Spawned like the start check: a slow mirror must not hold up serving.
    let pack_cfg = crate::updater::UpdateConfig {
        deliver_browser_pack: true,
        ..crate::updater::UpdateConfig::default()
    };
    match crate::updater::BrowserPackFetcher::new(&pack_cfg) {
        Ok(fetcher) => {
            let install = config.install.clone();
            let data = config.data.clone();
            let version = release.version.clone();
            drop(tokio::spawn(async move {
                let _state = crate::update::ensure_browser_pack_audited(
                    &install,
                    &data,
                    &version,
                    crate::update::BrowserPackPin::default(),
                    move |pin| {
                        let fetcher = fetcher.clone();
                        async move { fetcher.fetch(pin).await }
                    },
                )
                .await;
            }));
        }
        Err(error) => {
            eprintln!("summrise-device: cannot build the managed browser pack fetcher: {error}")
        }
    }
    // **THE ONE PROCESS A CHANNEL UPDATE REPLACES REPAIRS THE TASK.** The launcher is stable and is
    // written only by an installer, so an old installer's split-command registration survives a
    // channel update. This start is that update's first moment under the new build: a task whose
    // action is not the quoted `repair.cmd` is re-registered with the installer's five-minute
    // trigger (the launcher applies the same decision at boot and after an apply). Best effort —
    // the device serves whether or not the machine lets it rewrite the task.
    crate::repair_task::ensure(&config.install);
    // C1: a fresh install has no `<data>/workspace`, and no earlier step creates it. The files
    // capability's root is the device's own directory, created here before anything can call it;
    // otherwise every `files.*` call on a new device is `NotFound` with no MCP tool to fix it.
    ensure_files_root(&config)?;
    // M5/M4a: the persisted pin floor is installed before the hub boot opens the control role
    // or any entry door. A hub has no console endpoint to seed a pin from, so it preloads the
    // persisted floor only here; a node keeps the console-seeded `boot_pin` after its bootstrap
    // enrollment below. One custody path either way: `node::boot_pin` is the only installer.
    let hub_boot_pin = config.role.role == crate::config::Role::Hub;
    if hub_boot_pin {
        let identity = crate::identity::load_or_mint(&config.data)?;
        crate::node::boot_pin(
            &config.data,
            &identity,
            None,
            crate::http::now_ms().max(0) as u64,
        )
        .map_err(|error| crate::hub::HubError::refused(error.code(), error.to_string()))?;
    }
    // The hub role opens its control role before anything binds: a node returns `None` without
    // touching the control store or the entry port, and a hub whose control role cannot open
    // refuses startup (no partial hub, no fallback to a console link).
    let hub = crate::hub::open(&config)?;
    // A hub has no console credential to seed its in-memory pin body; the opened control role is
    // the authority for its own workspace and epoch, so seed the same boot pin the entry and self
    // target admission verify against (the persisted floor was preloaded above).
    if let Some(runtime) = hub.as_ref() {
        if let Some((workspace, epoch)) = runtime.auth.workspace_pin.clone() {
            crate::node::seed_pin(crate::node::WorkspacePin::from_credential(
                &workspace, epoch,
            ));
        }
    }
    // I1: a swap can finish while this app keeps serving (a failed candidate rolls back to this
    // build, or an applied build is this one after a restart). The start reads both swap files once;
    // this thread reads them every second so neither a pending stage nor a finished swap stays
    // stale between restarts (the request is transient — the supervisor consumes it on a 2 s poll).
    crate::store::spawn_swap_result_watcher(store.clone());
    // The enrollment credential is loaded before serving: an unreadable or unverifiable credential
    // is a startup error naming the file, not a device that silently boots unpinned.
    // A deployment that cannot pass a code on a command line leaves `<data>/console-bootstrap.json`:
    // one enrolment, at first start, and the file deletes itself as the receipt. It runs before the
    // credential is loaded, because a successful enrolment is what writes the credential and the
    // deployment link.
    // A node may carry a bootstrap enrollment file; the hub is a node first and self-enrolls
    // through its control role, so the one-shot bootstrap client is a node path only.
    if config.role.role == crate::config::Role::Node {
        if let Some(outcome) =
            crate::enroll::enroll_from_bootstrap(&config.data, &config.install).await
        {
            match outcome {
                Ok(enrollment) => eprintln!(
                    "summrise-device: enrolled {} from the bootstrap file",
                    enrollment.id
                ),
                Err(error) => eprintln!(
                    "summrise-device: the bootstrap enrolment failed ({error}); the file is kept for the next start"
                ),
            }
        }
    }
    // S5 P4: the console-free enrollment credential loader (`<data>/console-token.json`). When the
    // file exists it verifies the node identity and any v1 credential unconditionally; absence is
    // the legacy unpinned node (`None`).
    let boot_credential = crate::enroll::load_boot_credential(&config.data)?;
    // M5: the persisted workspace pin is loaded (or seeded from the verified credential) and
    // installed before anything serves. The entry door reads the boot pin and the process floor
    // when it opens (http::serve), so this must not be left to a later task that may race it.
    // `load_or_mint` creates `<data>/identity.key` on a first start — the same identity the mesh
    // link loads below and the pin file is signed with.
    if !hub_boot_pin {
        let identity = crate::identity::load_or_mint(&config.data)?;
        crate::node::boot_pin(
            &config.data,
            &identity,
            boot_credential
                .as_ref()
                .and_then(|credential| credential.pin()),
            crate::http::now_ms().max(0) as u64,
        )?;
    }
    // The mesh link is built before serving for the same reason: a broker URL the rendezvous
    // cannot speak, or an identity file that is not this device's key, is a startup error naming
    // the fact rather than a device that silently serves nothing on the mesh. `None` — no
    // `--mesh-broker` — starts nothing.
    let mesh = crate::mesh::MeshLink::from_config(&config)?;
    // A device told where its releases live checks on its own schedule; a device told nothing is
    // exactly what it was before this existed. An unreadable source is a startup error naming the
    // file rather than a device that silently never updates.
    //
    // The checker is the one way a check starts: this start and the schedule both call it, and
    // its guard makes two wake-ups one check. The start check is a task, not an await: a slow
    // mirror must not keep the device from serving, and the schedule's jittered first check is
    // skipped by the guard rather than run five minutes after this one. S5 P4 retired the console
    // channel's reconnect wake; the schedule is the remaining trigger beside this start.
    if let Some(source) = crate::update_source::UpdateSource::load(&config.data)? {
        // The source's transport choice is the check's transport choice: a scheduler that fetched
        // with the default (https-only) config would refuse the very mirror the operator named with
        // `--allow-plaintext`, and every interval would log the same refusal.
        let update_config = crate::updater::UpdateConfig {
            allow_plaintext: source.allow_plaintext,
            deliver_browser_pack: true,
            ..crate::updater::UpdateConfig::default()
        };
        let checker = std::sync::Arc::new(crate::update_check::UpdateChecker::production(
            store.clone(),
            config.install.clone(),
            config.data.clone(),
            source.clone(),
            update_config,
            config.supervised,
            config.port,
        ));
        drop(checker.start());
        crate::update_source::spawn(config.data.clone(), source, std::sync::Arc::clone(&checker));
    }
    // The helper is optional. Without its token the logged-in user's shell can never register, and
    // every tool still works; the only loss is a browser in the user's session.
    let helper = match crate::helper::Helper::start() {
        Ok(helper) => {
            let helper = std::sync::Arc::new(helper);
            crate::helper::install(helper.clone());
            Some(helper)
        }
        Err(error) => {
            eprintln!("summrise-device: no helper token this boot: {error}");
            None
        }
    };
    // The port is a deployment choice, and the tray and the browser helper have to find it without a
    // constant. This file is the one source that cannot disagree with the running process: written by
    // the process that bound the port, read by both of them. Best effort — a data directory that
    // refuses the write must not stop the device.
    let port_file = config.data.join("device.port");
    if let Err(error) = std::fs::write(&port_file, config.port.to_string()) {
        eprintln!(
            "summrise-device: could not write {}: {error}",
            port_file.display()
        );
    }
    if let Err(error) = crate::helper::publish_port(config.port) {
        eprintln!("summrise-device: could not publish the port for the tray: {error}");
    }
    // One plugin host for the process: created before the router (the router's MCP service takes it),
    // started before the listener accepts a call, and stopped after `serve` returns so the graceful
    // Ctrl+C path kills the children rather than leaving them behind a dead device.
    let plugin_host = std::sync::Arc::new(crate::plugins::host::PluginHost::load(&config.data));
    // The journal exists before the plugins start: their first start is a lifecycle event too. A
    // journal that cannot be opened leaves the device serving without events rather than refusing
    // to start.
    let bus: Option<std::sync::Arc<summrise_bus::Bus>> = match summrise_bus::Bus::open(&config.data)
    {
        Ok(bus) => Some(std::sync::Arc::new(bus)),
        Err(error) => {
            eprintln!("summrise-device: the event journal is unavailable: {error}");
            None
        }
    };
    if let Some(bus) = &bus {
        plugin_host.attach_bus(std::sync::Arc::clone(bus));
    }
    plugin_host.start_all().await;
    // This boot's transaction-id scope, minted once from the OS random source: a restart mints a
    // new one, so an old row in the audit tail cannot join a new record.
    let txn_boot = crate::txns::boot_nonce();
    let serving = crate::http::serve(
        config,
        store,
        mesh,
        hub,
        helper,
        std::sync::Arc::clone(&plugin_host),
        bus,
        txn_boot,
    )
    .await;
    plugin_host.stop_all().await;
    serving?;
    Ok(())
}

/// Why the device cannot serve: the startup facts it owns could not be established.
#[derive(Debug)]
enum StartupError {
    /// The files capability's sandbox root could not be created.
    FilesRoot {
        /// The configured root, as the operator sees it in the error and the config.
        path: PathBuf,
        /// The filesystem's refusal.
        source: io::Error,
    },
}

impl std::fmt::Display for StartupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartupError::FilesRoot { path, source } => write!(
                f,
                "cannot create the files root {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for StartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StartupError::FilesRoot { source, .. } => Some(source),
        }
    }
}

/// Create the `files` capability's root when a fresh install does not have it.
///
/// A restart with the root already present is a success, not an error. A root path that exists as
/// a file, or whose parents cannot be created, is a typed startup error that names the configured
/// path: the device refuses to serve a files capability whose sandbox cannot be established.
fn ensure_files_root(config: &Config) -> Result<(), StartupError> {
    for root in std::iter::once(&config.files_root).chain(config.files_shared_root.iter()) {
        fs::create_dir_all(root).map_err(|source| StartupError::FilesRoot {
            path: root.clone(),
            source,
        })?;
    }
    Ok(())
}

/// Write the initial state document when there is none, record every later start, and fold in the
/// swap files that were written while no app was recording.
///
/// An existing document is refreshed in place: liveness and the release facts follow this process,
/// and sessions are kept. A corrupt document is never replaced: startup's job is to serve the API
/// that can report the corruption, and rewriting the file would destroy the evidence the report is
/// about. The swap request and result are applied after `refresh_start`, so their phase and verdict
/// win over "started"; an apply no result file names is recorded last, from the version change this
/// claimed start proves and at the boot moment the restart journal also records.
pub(crate) fn ensure_state(
    store: &Store,
    claimed: bool,
    started_at_ms: u64,
) -> std::io::Result<()> {
    let (mut state, previous_version) = if store.exists() {
        match store.load() {
            Ok(mut state) => {
                // The version this document was written under is what this start can be compared
                // with; `refresh_start` replaces it with this process's release.
                let previous_version = state.install.version.clone();
                // A start that claims a release replaces the identity facts; a start that claims
                // nothing refreshes only its own liveness, so a development run cannot rewrite what
                // the launcher recorded.
                if claimed {
                    store.refresh_start(&mut state);
                } else {
                    store.refresh_liveness(&mut state);
                }
                (state, Some(previous_version))
            }
            Err(error) => {
                // A torn document must not leave a device degraded until a human deletes a file: the
                // state is a cache of identity the install can rebuild. The old bytes are kept as
                // `state.json.bad` and the event log says what happened; the fresh document is the
                // one this start will use.
                let quarantined = store.quarantine_state();
                let events = store.data_dir().join("events.jsonl");
                let _ = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&events)
                    .and_then(|mut file| {
                        use std::io::Write as _;
                        writeln!(
                            file,
                            "{}",
                            serde_json::json!({
                                "ts_ms": summrise_release::now_ms(),
                                "event": "state_quarantined",
                                "path": store.state_path().display().to_string(),
                                "quarantined": quarantined.as_ref().map(|path| path.display().to_string()),
                                "error": error.to_string(),
                            })
                        )
                    });
                eprintln!(
                    "summrise-device: the state file was unreadable ({error}); kept it and rebuilt the document"
                );
                (store.initial(), None)
            }
        }
    } else {
        (store.initial(), None)
    };
    // I3: a repair the launcher made while this app was down is a fact in the document, not a
    // sentence in a log nobody reads. Ingest runs before the swap files so a rolled-back update's
    // verdict ("rolled back from X") stays the last word on a start that both repaired and rolled
    // back. The request is folded before the result so a start that finds both ends at the outcome.
    store.ingest_repairs(&mut state)?;
    store.ingest_swap_request(&mut state)?;
    store.apply_swap_result(&mut state)?;
    // A claimed start whose release differs from the previous document's version is the one moment
    // this device knows an install happened without an updater answer: record it, so the panel and
    // the console name the version that is running rather than the last one an answer happened to.
    if claimed {
        if let Some(previous_version) = previous_version.as_deref() {
            store.record_version_change(&mut state, previous_version, started_at_ms);
        }
    }
    // A start that cannot WRITE the document is a device whose disk is full or whose data directory
    // was made read-only: the identity facts were read successfully, so the device must serve rather
    // than exit — exiting takes the console channel with it, exactly when an operator needs it. The
    // failure is loud because every later write will fail the same way.
    if let Err(error) = store.save(&state) {
        eprintln!(
            "summrise-device: the state document could not be written ({error}); serving with the facts read at start"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::ffi::OsString;
    use std::fs;

    use summrise_core::{
        ServiceState, Update, UpdateCheck, UpdateCheckTrigger, UpdateOutcome, UpdatePhase,
        VerdictOutcome, SCHEMA_VERSION,
    };

    use crate::config::Release;
    use crate::test_support::TempDir;

    /// The boot moment the startup tests fix, so a recorded apply has one exact time to name.
    const START_MS: u64 = 1_794_045_000_000;

    /// A boot of `version` over one install/data pair; the launcher's release facts are the claim.
    fn release_store(dir: &TempDir, version: &str) -> Store {
        Store::new(
            dir.join("install"),
            dir.join("data"),
            Release {
                version: version.to_owned(),
                sha256: "ab".repeat(32),
                channel: "canary".to_owned(),
            },
        )
    }

    /// The document a device was running before it updated: the old apply, and any check it kept.
    fn save_previous(store: &Store, update: Update) {
        let mut state = store.initial();
        state.update = update;
        store
            .save(&state)
            .expect("the previous document is written");
    }

    fn store_in(dir: &TempDir) -> Store {
        Store::new(dir.join("install"), dir.join("data"), Release::standalone())
    }

    #[test]
    fn an_absent_state_file_is_created_at_startup() {
        let dir = TempDir::new("startup-absent");
        let store = store_in(&dir);

        ensure_state(&store, true, START_MS).expect("startup can write the initial document");

        assert!(store.exists());
        let state = store.load().expect("what startup wrote is a document");
        assert_eq!(state.schema, SCHEMA_VERSION);
        assert_eq!(state.install.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(state.service.state, ServiceState::Running);
    }

    #[test]
    fn startup_creates_the_files_root_a_fresh_install_lacks() {
        let dir = TempDir::new("startup-files-root");
        let config = Config::parse(
            [
                OsString::from("--install"),
                dir.join("install").into_os_string(),
                OsString::from("--data"),
                dir.join("data").into_os_string(),
            ],
            |_| None,
        )
        .expect("install and data are enough");
        assert!(
            !config.files_root.exists(),
            "a fresh install has no workspace, which is what C1 was about"
        );

        ensure_files_root(&config).expect("startup creates the files capability's root");
        assert!(config.files_root.is_dir());

        ensure_files_root(&config).expect("a restart with the root already present is a success");
    }

    #[test]
    fn a_files_root_that_is_a_file_is_a_typed_startup_error() {
        let dir = TempDir::new("startup-files-root-file");
        let config = Config::parse(
            [
                OsString::from("--install"),
                dir.join("install").into_os_string(),
                OsString::from("--data"),
                dir.join("data").into_os_string(),
            ],
            |_| None,
        )
        .expect("install and data are enough");
        fs::create_dir_all(config.files_root.parent().expect("the data directory"))
            .expect("the data directory is creatable");
        fs::write(&config.files_root, b"not a directory").expect("the blocking file");

        let error = ensure_files_root(&config).expect_err("a file cannot become the files root");

        assert!(
            matches!(&error, StartupError::FilesRoot { path, .. } if path == &config.files_root),
            "the typed error names the configured root: {error:?}"
        );
        assert!(
            error
                .to_string()
                .contains(&config.files_root.display().to_string()),
            "the message names the path the operator has to fix: {error}"
        );
    }

    #[test]
    fn a_start_records_the_release_flags_not_the_crate_version() {
        let dir = TempDir::new("startup-release-flags");
        let config = Config::parse(
            [
                "--install",
                "/opt/summrise",
                "--data",
                "/var/lib/summrise",
                "--release-version",
                "9.9.9",
                "--release-sha",
                "b1946ac92492d2347c6235b4d2611184",
            ]
            .into_iter()
            .map(OsString::from),
            |_| None,
        )
        .expect("the launcher's command line parses");
        assert_ne!(config.release().version, env!("CARGO_PKG_VERSION"));
        let store = Store::new(dir.join("install"), dir.join("data"), config.release());

        ensure_state(&store, true, START_MS).expect("startup can write the initial document");

        let state = store.load().expect("what startup wrote is a document");
        assert_eq!(state.install.version, "9.9.9");
        assert_eq!(state.baseline.version, "9.9.9");
        assert_eq!(state.baseline.sha256, "b1946ac92492d2347c6235b4d2611184");
        assert_eq!(
            state.baseline.exe,
            store.baseline_exe_path().display().to_string()
        );
        assert_eq!(state.last_verdict.detail, "started 9.9.9");
    }

    #[test]
    fn a_restart_refreshes_the_service_pid_started_at_and_release_facts() {
        let dir = TempDir::new("startup-refresh");
        let store = store_in(&dir);
        let mut state = store.initial();
        state.install.version = "9.9.9".to_owned();
        state.baseline.version = "9.9.9".to_owned();
        state.baseline.sha256 = "00".repeat(32);
        state.last_verdict.detail = "first start".to_owned();
        state.service.pid = 1;
        state.service.started_at = "1970-01-01T00:00:00Z".to_owned();
        state.service.state = ServiceState::Stopped;
        store.save(&state).expect("the fixture is written");

        ensure_state(&store, true, START_MS).expect("startup records the new start");

        let after = store.load().expect("the document is readable");
        assert_eq!(
            after.install.version,
            env!("CARGO_PKG_VERSION"),
            "a restart records the release it was started as, not a stale install fact"
        );
        assert_eq!(after.baseline.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            after.baseline.sha256, "",
            "the standalone fixture has no verified digest"
        );
        assert_eq!(
            after.last_verdict.detail,
            format!("started {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            after.service.pid,
            std::process::id(),
            "the document names the live process, not the previous one"
        );
        assert_ne!(
            after.service.started_at, "1970-01-01T00:00:00Z",
            "the start time is this start's, not the previous one's"
        );
        assert!(
            after.service.started_at.ends_with('Z'),
            "the refreshed timestamp stays RFC 3339 UTC: {}",
            after.service.started_at
        );
        assert_eq!(after.service.state, ServiceState::Running);
    }

    /// **THE MEASURED 2.0.10 DOCUMENT NAMED A TREE THAT NO LONGER EXISTS.** `state.json` said
    /// `install.dir = C:\SummriseInstall` while the device ran from `C:\Program Files\Summrise`:
    /// only the initial document ever wrote the directory, so a claimed start must record the root
    /// it runs from without disturbing the apply the start proves.
    #[test]
    fn a_claimed_start_repairs_a_state_document_that_names_the_old_install_root() {
        let dir = TempDir::new("startup-repair-install-root");
        let before = release_store(&dir, "2.0.10");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: Some("2.0.10".to_owned()),
                outcome: Some(UpdateOutcome::Applied),
                last_result_at_ms: Some(1_793_819_465_957),
                last_check: None,
            },
        );
        let mut stale = before.load().expect("the previous document loads");
        stale.install.dir = r"C:\SummriseInstall".to_owned();
        before.save(&stale).expect("the stale location is written");

        let after = release_store(&dir, "2.0.11");
        ensure_state(&after, true, START_MS).expect("startup records the new start");

        let state = after.load().expect("the document loads");
        assert_eq!(
            state.install.dir,
            dir.join("install").display().to_string(),
            "the directory is where this process runs, not the tree the first document named: {state:?}"
        );
        assert_eq!(state.install.version, "2.0.11");
        assert_eq!(state.update.to.as_deref(), Some("2.0.11"));
        assert_eq!(state.update.outcome, Some(UpdateOutcome::Applied));
    }

    /// **THE UPDATE THAT CHANGED THE VERSION IS THE ONE THE STORY MUST NAME.** The measured 9VH
    /// shape: the document's last answer was `applied to 0.3.273` on 2026-11-05, while the process
    /// that starts is 0.3.289 (the restart journal since carries 0.3.284 → 0.3.289). Nothing folded
    /// that version change into `update` — the versioned handoff writes no `swap.result.json` — so
    /// the panel and the console kept naming a two-day-old target. The start proves the change, and
    /// the boot's own moment is the only honest time to record: the journal writes the same value.
    #[test]
    fn a_version_change_records_the_apply_that_made_it() {
        let dir = TempDir::new("startup-version-apply");
        let before = release_store(&dir, "0.3.288");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: Some("0.3.273".to_owned()),
                outcome: Some(UpdateOutcome::Applied),
                last_result_at_ms: Some(1_793_819_465_957),
                last_check: None,
            },
        );

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("startup records the new version");

        let state = after.load().expect("the document loads");
        assert_eq!(state.install.version, "0.3.289");
        assert_eq!(
            state.update.to.as_deref(),
            Some("0.3.289"),
            "the apply that made the running version is the last target: {state:?}"
        );
        assert_eq!(state.update.outcome, Some(UpdateOutcome::Applied));
        assert_eq!(
            state.update.last_result_at_ms,
            Some(START_MS),
            "the result is the boot's own journal moment, not an invented time"
        );
        assert_eq!(
            state.last_verdict.detail, "started 0.3.289",
            "the verdict stays this start's sentence; the apply is update.outcome"
        );
        // The panel reads the document directly, so the state assertions above are the whole
        // story now that the console status frame retired (S5 P4).
    }

    /// The measured CPH shape adds the check the device kept: the apply that made 0.3.289 is the
    /// last target, and the machine's own last check survives it. A record that reset the check
    /// would make a device that looked this morning read as if it never had.
    #[test]
    fn a_recorded_version_change_keeps_the_last_check() {
        let dir = TempDir::new("startup-version-apply-check");
        let before = release_store(&dir, "0.3.288");
        let check_at = 1_794_047_864_847;
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: Some("0.3.275".to_owned()),
                outcome: Some(UpdateOutcome::Applied),
                last_result_at_ms: Some(1_793_863_270_084),
                last_check: Some(UpdateCheck {
                    at_ms: check_at,
                    trigger: UpdateCheckTrigger::Channel,
                }),
            },
        );

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("startup records the new version");

        let state = after.load().expect("the document loads");
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
        assert_eq!(state.update.last_result_at_ms, Some(START_MS));
        assert_eq!(
            state.update.last_check,
            Some(UpdateCheck {
                at_ms: check_at,
                trigger: UpdateCheckTrigger::Channel,
            }),
            "the last check is this device's own fact and is not replaced by an apply"
        );
    }

    /// The measured 84T shape: no recorded outcome and no check after 0.3.280 → 0.3.289. The
    /// version change is enough to record the apply; the missing check stays missing rather than
    /// borrowing the boot moment.
    #[test]
    fn a_version_change_with_no_previous_outcome_or_check_records_only_the_apply() {
        let dir = TempDir::new("startup-version-apply-none");
        let before = release_store(&dir, "0.3.280");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: None,
                outcome: None,
                last_result_at_ms: None,
                last_check: None,
            },
        );

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("startup records the new version");

        let state = after.load().expect("the document loads");
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
        assert_eq!(state.update.outcome, Some(UpdateOutcome::Applied));
        assert_eq!(state.update.last_result_at_ms, Some(START_MS));
        assert_eq!(
            state.update.last_check, None,
            "no check was recorded, so none is invented"
        );
    }

    /// A fresh install has no previous version to compare with, so it has no apply to record: the
    /// card's `none / none / never` is the honest first-run shape, not a fabricated 0.3.289 result.
    #[test]
    fn a_fresh_install_records_no_apply_of_its_own_version() {
        let dir = TempDir::new("startup-version-fresh");
        let store = release_store(&dir, "0.3.289");

        ensure_state(&store, true, START_MS).expect("the fresh document is written");

        let state = store.load().expect("the document loads");
        assert_eq!(state.install.version, "0.3.289");
        assert_eq!(state.update.to, None);
        assert_eq!(state.update.outcome, None);
        assert_eq!(state.update.last_result_at_ms, None);
        assert_eq!(
            state.last_verdict.detail, "started 0.3.289",
            "the start is still the fresh install's verdict"
        );
    }

    /// A restart on the same version is not a new apply: the recorded moment is the boot that
    /// changed the version, and a later ordinary restart must not move it forward.
    #[test]
    fn a_same_version_restart_keeps_the_recorded_apply_moment() {
        let dir = TempDir::new("startup-version-same");
        let first_boot = 1_794_000_000_000;
        let before = release_store(&dir, "0.3.289");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: Some("0.3.289".to_owned()),
                outcome: Some(UpdateOutcome::Applied),
                last_result_at_ms: Some(first_boot),
                last_check: None,
            },
        );

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("the restart is recorded");

        let state = after.load().expect("the document loads");
        assert_eq!(
            state.update.last_result_at_ms,
            Some(first_boot),
            "an ordinary restart is not another apply"
        );
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
    }

    /// A start under an OLDER release is a rollback (two failed starts roll `current.txt` back), not
    /// an apply of the restored version. The document still names the candidate's failed start; the
    /// old apply must stay where it was, not be re-stamped as a fresh success at the rollback boot.
    #[test]
    fn a_start_under_an_older_release_is_not_recorded_as_an_apply() {
        let dir = TempDir::new("startup-version-rollback");
        let candidate = release_store(&dir, "0.3.290");
        let old_apply = 1_793_900_000_000;
        let mut state = candidate.initial();
        state.update = Update {
            phase: UpdatePhase::Idle,
            to: Some("0.3.289".to_owned()),
            outcome: Some(UpdateOutcome::Applied),
            last_result_at_ms: Some(old_apply),
            last_check: None,
        };
        candidate
            .save(&state)
            .expect("the candidate's document is written");

        let restored = release_store(&dir, "0.3.289");
        ensure_state(&restored, true, START_MS).expect("the rollback start is recorded");

        let state = restored.load().expect("the document loads");
        assert_eq!(
            state.update.last_result_at_ms,
            Some(old_apply),
            "the old apply is history, not a result of the rollback start"
        );
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
    }

    /// When the updater DID leave a result for this version, that answer is the record: its own
    /// `at_ms` is the apply moment, and the boot must not replace it with a later one. This is the
    /// no-invented-times rule in the other direction — the exact fact wins over the inference.
    #[test]
    fn an_updater_result_for_the_running_version_keeps_its_own_moment() {
        let dir = TempDir::new("startup-version-result");
        let before = release_store(&dir, "0.3.288");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: Some("0.3.273".to_owned()),
                outcome: Some(UpdateOutcome::Applied),
                last_result_at_ms: Some(1_793_819_465_957),
                last_check: None,
            },
        );
        let result_at = START_MS - 5_000;
        let result = serde_json::json!({
            "outcome": "applied",
            "version": "0.3.289",
            "sha256": "ab".repeat(32),
            "at_ms": result_at,
        });
        let result_path = before.swap_result_path();
        std::fs::create_dir_all(result_path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        std::fs::write(&result_path, result.to_string()).expect("the result is written");

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("startup folds the result in");

        let state = after.load().expect("the document loads");
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
        assert_eq!(state.update.outcome, Some(UpdateOutcome::Applied));
        assert_eq!(
            state.update.last_result_at_ms,
            Some(result_at),
            "the supervisor's own apply moment is the record, not the later boot"
        );
        assert_eq!(state.last_verdict.detail, "updated to 0.3.289");
    }

    /// A stale result for an older version is history, not this start's answer. The version change
    /// is newer than it in every sense, so it is still recorded; only a result naming the running
    /// version can claim the moment.
    #[test]
    fn a_stale_result_for_an_older_version_does_not_block_the_version_change() {
        let dir = TempDir::new("startup-version-stale-result");
        let before = release_store(&dir, "0.3.288");
        save_previous(
            &before,
            Update {
                phase: UpdatePhase::Idle,
                to: None,
                outcome: None,
                last_result_at_ms: None,
                last_check: None,
            },
        );
        let stale_at: u64 = 1_793_800_000_000;
        let stale = serde_json::json!({
            "outcome": "applied",
            "version": "0.3.273",
            "sha256": "cd".repeat(32),
            "at_ms": stale_at,
        });
        let stale_path = before.swap_result_path();
        std::fs::create_dir_all(stale_path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        std::fs::write(&stale_path, stale.to_string()).expect("the stale result is written");

        let after = release_store(&dir, "0.3.289");
        ensure_state(&after, true, START_MS).expect("startup records the version change");

        let state = after.load().expect("the document loads");
        assert_eq!(state.update.to.as_deref(), Some("0.3.289"));
        assert_eq!(state.update.last_result_at_ms, Some(START_MS));
    }

    /// A data directory that cannot be written (a full disk, a read-only volume, a permissions
    /// mishap) must not take the device down: the facts were read, so the device serves and says the
    /// write failed. Exiting would lose the console channel exactly when it is needed.
    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn a_state_document_that_cannot_be_written_does_not_stop_the_start() {
        let dir = TempDir::new("startup-readonly");
        let store = store_in(&dir);
        std::fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
        ensure_state(&store, true, START_MS).expect("the first start writes the document");

        let mut attributes = std::fs::metadata(store.state_path())
            .expect("the document exists")
            .permissions();
        attributes.set_readonly(true);
        std::fs::set_permissions(store.state_path(), attributes.clone())
            .expect("the document is made read-only");

        ensure_state(&store, true, START_MS).expect("a failed write does not stop the start");

        attributes.set_readonly(false);
        let _ = std::fs::set_permissions(store.state_path(), attributes);
    }

    #[test]
    fn a_corrupt_state_file_is_quarantined_and_the_document_is_rebuilt() {
        let dir = TempDir::new("startup-corrupt");
        let store = store_in(&dir);
        std::fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
        std::fs::write(store.state_path(), "{ not a document").expect("the fixture is written");

        ensure_state(&store, true, START_MS).expect("a corrupt document does not stop the process");

        // The device is not left needing an operator: the unreadable bytes are kept as evidence and
        // the document the install can describe is written in their place.
        let quarantined = std::fs::read_to_string(store.state_path().with_extension("json.bad"))
            .expect("the corrupt bytes are kept");
        assert_eq!(quarantined, "{ not a document");
        let rebuilt = store.load().expect("the rebuilt document is readable");
        assert_eq!(
            rebuilt.install.dir,
            dir.join("install").display().to_string()
        );
        let events = std::fs::read_to_string(store.data_dir().join("events.jsonl"))
            .expect("the recovery is recorded");
        assert!(
            events.contains("state_quarantined"),
            "the event log says what happened: {events}"
        );
    }

    /// I3 wiring: a start consumes the launcher's repair records. The reader and the ingest have
    /// their own tests; this proves `ensure_state` actually runs it and that the verdict reaches the
    /// document the operator quotes.
    #[test]
    fn a_start_ingests_the_launchers_repair_record() {
        let dir = TempDir::new("startup-repair");
        let store = store_in(&dir);
        ensure_state(&store, true, START_MS).expect("the first start writes the document");
        let sha = "cd".repeat(32);
        let line = format!(
            r#"{{"ts_ms":1700000000000,"kind":"repaired","from":"baseline","sha256":"{sha}"}}"#
        );
        std::fs::create_dir_all(store.repair_log_path().parent().unwrap())
            .expect("the install directory is creatable");
        std::fs::write(store.repair_log_path(), format!("{line}\n"))
            .expect("the launcher's repair log is written");

        ensure_state(&store, true, START_MS).expect("the next start ingests the repair");

        let state = store.load().expect("the document loads");
        assert_eq!(state.last_verdict.outcome, VerdictOutcome::Repaired);
        assert!(
            state.last_verdict.detail.contains("repaired from baseline"),
            "the verdict is the evidence sentence: {}",
            state.last_verdict.detail
        );
        assert!(
            state.repair_offset > 0,
            "the document tracks the log position"
        );
        let events = std::fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("the event log is written");
        assert!(
            events.contains("repaired_from_baseline"),
            "the event log carries the same fact: {events}"
        );
    }

    #[test]
    fn a_start_records_a_pending_stage_request_written_while_no_app_was_serving() {
        let dir = TempDir::new("startup-request");
        let store = store_in(&dir);
        store.save(&store.initial()).expect("the fixture saves");
        let request_path = store.swap_request_path();
        std::fs::create_dir_all(request_path.parent().expect("the request has a parent"))
            .expect("the install directory is creatable");
        std::fs::write(
            request_path,
            serde_json::json!({
                "requested_at_ms": 1_000,
                "version": "2.0.4",
                "sha256": "b1946ac92492d2347c6235b4d2611184",
            })
            .to_string(),
        )
        .expect("the request is written");

        ensure_state(&store, true, START_MS).expect("startup records the pending stage");

        let state = store.load().expect("the document loads");
        assert_eq!(
            state.update.phase,
            UpdatePhase::Staged,
            "the CLI left a request, not a state write; the app records the stage it names"
        );
        assert_eq!(state.update.to.as_deref(), Some("2.0.4"));
        assert_eq!(state.update.outcome, None);
    }

    #[test]
    fn a_start_records_a_swap_result_written_while_no_app_was_serving() {
        let dir = TempDir::new("startup-result");
        let store = store_in(&dir);
        store.save(&store.initial()).expect("the fixture saves");
        let result = serde_json::json!({
            "outcome": "applied",
            "version": "2.0.4",
            "at_ms": 1_234,
        });
        let result_path = store.swap_result_path();
        std::fs::create_dir_all(result_path.parent().expect("the result has a parent"))
            .expect("the install directory is creatable");
        std::fs::write(result_path, result.to_string()).expect("the result is written");
        // The request the stager left behind is still on disk (a supervisor that finished without
        // removing it, or a crash between the two writes). The result must be the last word.
        let request_path = store.swap_request_path();
        std::fs::write(
            request_path,
            serde_json::json!({
                "requested_at_ms": 1_233,
                "version": "2.0.4",
                "sha256": "b1946ac92492d2347c6235b4d2611184",
            })
            .to_string(),
        )
        .expect("the request is written");

        ensure_state(&store, true, START_MS)
            .expect("startup records both the start and the swap files");

        let state = store.load().expect("the document loads");
        assert_eq!(state.update.outcome, Some(UpdateOutcome::Applied));
        assert_eq!(state.update.last_result_at_ms, Some(1_234));
        assert_eq!(
            state.update.phase,
            UpdatePhase::Idle,
            "a finished swap is not left saying staged"
        );
        assert_eq!(state.last_verdict.detail, "updated to 2.0.4");
        assert_eq!(
            state.last_verdict.outcome,
            summrise_core::VerdictOutcome::Ok
        );
    }

    /// A source-reading test on purpose: the wiring lives in `run()`, which needs a live Config,
    /// Store and DeviceLock, so a behavioural unit test could only observe it by booting the whole
    /// service. `ignored_tests_have_a_runner.rs` already uses this source-scan style in this crate.
    /// Reading the real `startup.rs` makes a silent deletion of the audited re-check (or of its
    /// `deliver_browser_pack` flag) fail the suite instead of leaving a green build with no proof.
    #[test]
    fn start_path_wires_the_post_swap_pack_audit() {
        // Git on Windows checks this file out with CRLF; normalise so the source-reading
        // assertions are about the statements, not the checkout's line endings.
        let startup = include_str!("startup.rs").replace("\r\n", "\n");
        let begin = startup
            .find("POST-SWAP PACK GUARANTEE")
            .expect("the start path documents its post-swap pack guarantee");
        let after = &startup[begin..];
        let end = after
            .find("THE ONE PROCESS A CHANNEL UPDATE REPLACES")
            .expect("the pack block ends before the repair-task step");
        let block = &after[..end];
        assert!(
            block.contains("deliver_browser_pack: true"),
            "the start path must build its fetcher with delivery enabled: {block}"
        );
        assert!(
            block.contains("update::ensure_browser_pack_audited("),
            "the start path must re-audit the pack after the swap: {block}"
        );
        assert!(
            block.contains("BrowserPackPin::default()"),
            "the start path must pass the production pin, not a synthetic one: {block}"
        );
    }

    /// **BOOT ORDER IS THE CUSTODY FLOOR.** The persisted floor must be installed before
    /// `hub::open` opens the control role and before any entry door can bind. A source-reading
    /// test because the real wiring lives in `run()`; it pins the exact statements and order,
    /// so deleting or moving the preload fails here instead of silently booting a hub under a
    /// stale floor.
    #[test]
    fn the_hub_boot_installs_the_persisted_floor_before_hub_open_and_any_entry() {
        // Git on Windows checks this file out with CRLF; normalise so the source-reading
        // assertions are about the statements, not the checkout's line endings.
        let startup = include_str!("startup.rs").replace("\r\n", "\n");
        let boot_block = startup
            .find("if hub_boot_pin {")
            .expect("the hub boot preloads the persisted floor");
        let boot_pin = startup[boot_block..]
            .find("crate::node::boot_pin(")
            .expect("the hub boot installs the persisted floor through node::boot_pin")
            + boot_block;
        let boot_pin_block = &startup[boot_block..(boot_pin + 400).min(startup.len())];
        assert!(
            boot_pin_block.contains("None,\n            crate::http::now_ms().max(0) as u64,"),
            "the hub preloads the persisted floor only (no console credential): {boot_pin_block}"
        );
        assert!(
            boot_pin_block.contains("HubError::refused(error.code()"),
            "a corrupt persisted pin refuses the hub boot with its closed code: {boot_pin_block}"
        );
        let hub_open = startup
            .find("let hub = crate::hub::open(&config)?;")
            .expect("the start path opens the hub role");
        let http_serve = startup
            .find("crate::http::serve(")
            .expect("the start path serves");
        assert!(
            boot_pin < hub_open,
            "the persisted floor is installed before hub::open ({boot_pin} < {hub_open})"
        );
        assert!(
            hub_open < http_serve,
            "the hub control role opens before serving can bind any entry door"
        );
        // The entry bind itself is inside http::serve, after the opened hub is matched.
        const HTTP_SERVE: &str = include_str!("../http/serve.rs");
        // The hub entry is served by `serve_entry_with_mcp_mode` (the MCP wiring and the group-host
        // mode are passed in); the source-reading check keys on that real call, which contains
        // `entry::serve_entry_with_mcp_mode(`.
        let entry = HTTP_SERVE
            .find("entry::serve_entry_with_mcp_mode(")
            .expect("http::serve mounts the hub entry");
        let listener = HTTP_SERVE
            .find("let listener = bind(&config).await?;")
            .expect("http::serve binds the local listener");
        assert!(
            entry < listener,
            "the entry door is served before the loopback listener binds (a refused hub binds nothing)"
        );
        // M5 P7: the hub's control broadcast attaches after the router armed the mesh link and
        // before the entry binds, so the boot fact is flushed by a serving hub only.
        let router = HTTP_SERVE
            .find("router::router_with_browser(")
            .expect("http::serve builds the router");
        let broadcast = HTTP_SERVE
            .find("crate::control_broadcast::attach(")
            .expect("http::serve attaches the hub control broadcast");
        assert!(
            router < broadcast && broadcast < entry,
            "the control broadcast attaches after the mesh link is armed and before entry bind \
             ({router} < {broadcast} < {entry})"
        );
    }
}
