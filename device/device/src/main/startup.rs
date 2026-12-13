//! The startup assembly: what the process establishes before it serves, and the two startup facts
//! it owns (the files capability's root and the state document).

use std::path::PathBuf;
use std::{fs, io};

use crate::config::Config;
use crate::store::{self, Store};
use crate::{
    console, enroll, helper, http, lock, mesh, plugins, restarts, update, update_check,
    update_source, updater,
};

pub(super) async fn run(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // The app owns `state.json`; two serving apps on one data directory would be two writers with
    // no arbitration between their read-modify-write saves. The lock is taken before the first
    // read or write and held for the whole run (dropping it closes the handle, which releases it).
    let _lock = lock::DeviceLock::acquire(&config.data)?;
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
    let restart = restarts::Restart {
        at_ms: started_at_ms,
        version: release.version.clone(),
        sha256: release.sha256.clone(),
        channel: release.channel.clone(),
        pid: std::process::id(),
    };
    if let Err(error) = restarts::record(&config.data, &restart) {
        eprintln!("summrise-device: the boot journal could not be written: {error}");
    }
    // POST-SWAP PACK GUARANTEE: a check at staging can observe `Present` while the pack is moved
    // away before the launcher swaps the binary. This start — the first one under the new version —
    // re-verifies the pinned pack once, unconditionally. An intact pack is a sha match with no
    // download; a missing pack is re-fetched from the pin. Either way the outcome is appended to
    // events.jsonl, so the swap's delivery decision is auditable even when stderr is not kept.
    // Spawned like the start check: a slow mirror must not hold up serving.
    let pack_cfg = updater::UpdateConfig {
        deliver_browser_pack: true,
        ..updater::UpdateConfig::default()
    };
    match updater::BrowserPackFetcher::new(&pack_cfg) {
        Ok(fetcher) => {
            let install = config.install.clone();
            let data = config.data.clone();
            let version = release.version.clone();
            drop(tokio::spawn(async move {
                let _state = update::ensure_browser_pack_audited(
                    &install,
                    &data,
                    &version,
                    update::BrowserPackPin::default(),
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
    // I1: a swap can finish while this app keeps serving (a failed candidate rolls back to this
    // build, or an applied build is this one after a restart). The start reads both swap files once;
    // this thread reads them every second so neither a pending stage nor a finished swap stays
    // stale between restarts (the request is transient — the supervisor consumes it on a 2 s poll).
    store::spawn_swap_result_watcher(store.clone());
    // A configured console link is loaded before serving: an unreadable registration is a startup
    // error naming the file, not a device that silently cannot be reached remotely.
    // A deployment that cannot pass a code on a command line leaves `<data>/console-bootstrap.json`:
    // one enrolment, at first start, and the file deletes itself as the receipt. It runs before the
    // console link is loaded, because a successful enrolment is what writes that link.
    if let Some(outcome) = enroll::enroll_from_bootstrap(&config.data, &config.install).await {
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
    let console = console::ConsoleEndpoint::from_config(&config)?;
    // The mesh link is built before serving for the same reason: a broker URL the rendezvous
    // cannot speak, or an identity file that is not this device's key, is a startup error naming
    // the fact rather than a device that silently serves nothing on the mesh. `None` — no
    // `--mesh-broker` — starts nothing.
    let mesh = mesh::MeshLink::from_config(&config)?;
    // A device told where its releases live checks on its own schedule; a device told nothing is
    // exactly what it was before this existed. An unreadable source is a startup error naming the
    // file rather than a device that silently never updates.
    //
    // The checker is the one way a check starts: this start, the console channel's return and the
    // schedule all call it, and its guard makes three wake-ups one check. The start check is a
    // task, not an await: a slow mirror must not keep the device from serving, and the schedule's
    // jittered first check is skipped by the guard rather than run five minutes after this one.
    let mut update_check = None;
    if let Some(source) = update_source::UpdateSource::load(&config.data)? {
        // The source's transport choice is the check's transport choice: a scheduler that fetched
        // with the default (https-only) config would refuse the very mirror the operator named with
        // `--allow-plaintext`, and every interval would log the same refusal.
        let update_config = updater::UpdateConfig {
            allow_plaintext: source.allow_plaintext,
            deliver_browser_pack: true,
            ..updater::UpdateConfig::default()
        };
        let checker = std::sync::Arc::new(update_check::UpdateChecker::production(
            store.clone(),
            config.install.clone(),
            config.data.clone(),
            source.clone(),
            update_config,
            config.supervised,
            config.port,
        ));
        drop(checker.start());
        update_source::spawn(config.data.clone(), source, std::sync::Arc::clone(&checker));
        update_check = Some(checker);
    }
    // The helper is optional. Without its token the logged-in user's shell can never register, and
    // every tool still works; the only loss is a browser in the user's session.
    let helper = match helper::Helper::start() {
        Ok(helper) => {
            let helper = std::sync::Arc::new(helper);
            helper::install(helper.clone());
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
    if let Err(error) = helper::publish_port(config.port) {
        eprintln!("summrise-device: could not publish the port for the tray: {error}");
    }
    // One plugin host for the process: created before the router (the router's MCP service takes it),
    // started before the listener accepts a call, and stopped after `serve` returns so the graceful
    // Ctrl+C path kills the children rather than leaving them behind a dead device.
    let plugin_host = std::sync::Arc::new(plugins::host::PluginHost::load(&config.data));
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
    let serving = http::serve(
        config,
        store,
        console,
        mesh,
        helper,
        std::sync::Arc::clone(&plugin_host),
        update_check,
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
pub(super) enum StartupError {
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
pub(super) fn ensure_files_root(config: &Config) -> Result<(), StartupError> {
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
pub(super) fn ensure_state(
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

    /// A source-reading test on purpose: the wiring lives in `run()`, which needs a live Config,
    /// Store and DeviceLock, so a behavioural unit test could only observe it by booting the whole
    /// service. `ignored_tests_have_a_runner.rs` already uses this source-scan style in this crate.
    /// Reading the real `startup.rs` makes a silent deletion of the audited re-check (or of its
    /// `deliver_browser_pack` flag) fail the suite instead of leaving a green build with no proof.
    #[test]
    fn start_path_wires_the_post_swap_pack_audit() {
        const STARTUP: &str = include_str!("startup.rs");
        let begin = STARTUP
            .find("POST-SWAP PACK GUARANTEE")
            .expect("the start path documents its post-swap pack guarantee");
        let after = &STARTUP[begin..];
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
}
