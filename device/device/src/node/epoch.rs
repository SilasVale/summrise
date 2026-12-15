//! The credential epoch pin: why an epoch-bearing credential is refused, how a
//! signed fact raises or confirms the pin, and the process-wide pin state.
//!
//! Split from `node.rs` by cluster.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use summrise_mesh::Identity;

use super::pin_file::{load, store, PinFileError, PinStore};
use super::{PinMismatch, WorkspacePin};

/// Why an epoch-bearing credential was refused. Fieldless: no workspace, device id or number
/// reaches a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EpochRefusal {
    /// The credential's epoch is below the pin.
    Stale,
    /// The credential's epoch equals the pin, but no signed fact has confirmed that pin. A device
    /// that was offline during a bump may hold a pin that is behind, so an equal epoch proves
    /// nothing on its own.
    Unconfirmed,
}

impl EpochRefusal {
    /// The closed-set name an audit row or a door may record.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Stale => "stale_epoch",
            Self::Unconfirmed => "epoch_unconfirmed",
        }
    }
}

impl fmt::Display for EpochRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stale => "the credential predates this device's epoch",
            Self::Unconfirmed => "this device has not confirmed its epoch with the console yet",
        })
    }
}

impl std::error::Error for EpochRefusal {}

/// Move P3-2's credential pin to a verified signed fact; `Ok(true)` only when it moved.
///
/// A different workspace is refused outright, a lower or equal epoch is a no-op, and only a higher
/// epoch for the pinned workspace raises the floor. A raise is also the confirmation: the fact that
/// raised the floor is signed and current, so it proves the pin. The workspace itself is never
/// re-adopted.
pub(crate) fn raise(
    pin: &mut Option<WorkspacePin>,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinMismatch> {
    match pin {
        None => {
            *pin = Some(WorkspacePin {
                workspace: workspace.to_owned(),
                grant_epoch: epoch,
                confirmed_at_ms: Some(now_ms),
            });
            Ok(true)
        }
        Some(current) => {
            if workspace != current.workspace() {
                return Err(PinMismatch::Workspace);
            }
            if epoch <= current.grant_epoch() {
                return Ok(false);
            }
            current.grant_epoch = epoch;
            current.confirmed_at_ms = Some(now_ms);
            Ok(true)
        }
    }
}

/// Confirm the pin from a signed control fact: an equal epoch confirms it, a higher one raises and
/// confirms it, and a lower one is a replay that changes nothing.
///
/// This is the one path that may confirm an equal epoch: the console writes its current epoch on
/// the channel, so a fact at the pinned epoch is the console's statement that the pin is current.
/// A credential at the same epoch is not that statement and never confirms (see [`raise`]).
pub(crate) fn confirm(
    pin: &mut Option<WorkspacePin>,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinMismatch> {
    if pin.is_none() {
        *pin = Some(WorkspacePin {
            workspace: workspace.to_owned(),
            grant_epoch: epoch,
            confirmed_at_ms: Some(now_ms),
        });
        return Ok(true);
    }
    let current = pin.as_mut().expect("the pin was just set");
    if workspace != current.workspace() {
        return Err(PinMismatch::Workspace);
    }
    if epoch < current.grant_epoch() {
        return Ok(false);
    }
    let raised = epoch > current.grant_epoch();
    if raised {
        current.grant_epoch = epoch;
    }
    // The first confirmation stands: a replay of the same fact must not extend it.
    let confirmed = raised || current.confirmed_at_ms.is_none();
    if confirmed {
        current.confirmed_at_ms = Some(now_ms);
    }
    Ok(raised || confirmed)
}

/// The one epoch admission both credential doors call.
///
/// Epoch 0 means a signer that predates the field: the legacy grant is admitted exactly as before.
/// With a pin, a lower epoch is stale and a higher one is admitted (the caller confirms the pin to
/// it). An equal epoch is admitted only once a signed fact has confirmed the pin; while it is
/// unconfirmed, `enforce_confirm` turns it into [`EpochRefusal::Unconfirmed`]. The flag is the
/// documented `SUMMRISE_C4_EPOCH_CONFIRM` rollback: off is today's admission.
pub(crate) fn admit_epoch(
    grant_epoch: u64,
    pin: Option<&WorkspacePin>,
    enforce_confirm: bool,
) -> Result<(), EpochRefusal> {
    if grant_epoch == 0 {
        return Ok(());
    }
    let Some(pin) = pin else {
        return Ok(());
    };
    if pin.admits(pin.workspace(), grant_epoch).is_err() {
        return Err(EpochRefusal::Stale);
    }
    if grant_epoch == pin.grant_epoch() && enforce_confirm && !pin.is_confirmed() {
        return Err(EpochRefusal::Unconfirmed);
    }
    Ok(())
}

static EPOCH_PIN: OnceLock<Mutex<Option<WorkspacePin>>> = OnceLock::new();

/// The persisted floor: the highest epoch a boot restored from, or a production pin write
/// installed in, the workspace pin file. It only rises; tests default to 0 and never install a
/// global store.
static PERSISTED_FLOOR: AtomicU64 = AtomicU64::new(0);

/// The persisted floor this process knows: 0 until a boot restores one or a production write
/// raises it.
pub(crate) fn persisted_floor() -> u64 {
    PERSISTED_FLOOR.load(Ordering::SeqCst)
}

/// Raise the process's persisted floor; never lowers it.
///
/// Private to this module on purpose: only the boot install and the production pin-movement
/// wrappers may call it. The explicit `*_with` surfaces and [`super::PinStore::record`] never
/// touch the global, so a unit test cannot pollute another test's floor.
fn set_persisted_floor(epoch: u64) {
    PERSISTED_FLOOR.fetch_max(epoch, Ordering::SeqCst);
}

/// The process floor as one pure decision: the deployment flag floor and the persisted floor,
/// whichever is higher.
///
/// A malformed deployment value revokes nothing (0, the documented O5 semantics) and still never
/// lowers the persisted floor.
pub(crate) fn process_floor_from(env_value: Option<&str>, persisted: u64) -> u64 {
    crate::entry::subkey::min_epoch_from(env_value).max(persisted)
}

/// The test-only gate that keeps a floor override atomic with respect to concurrent readers.
///
/// The persisted floor and the deployment flag are process-wide, and a test that sets either
/// for one window would otherwise race every other test that reads [`process_min_epoch`] at the
/// same time (entry, route, enrollment and browser tests legitimately read the floor they did
/// not set). Test builds keep a shared lock around every read; an override holds it exclusively
/// for its whole life, so a concurrent reader sees either the previous state or the override,
/// never a half-restored one. The override's own thread skips the shared lock (it already holds
/// the exclusive one). Production builds compile this gate away.
#[cfg(test)]
static FLOOR_READ_GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
thread_local! {
    static FLOOR_OVERRIDE_OWNER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn floor_read_gate() -> Option<std::sync::RwLockReadGuard<'static, ()>> {
    if FLOOR_OVERRIDE_OWNER.with(std::cell::Cell::get) {
        return None;
    }
    Some(
        FLOOR_READ_GATE
            .read()
            .unwrap_or_else(|poison| poison.into_inner()),
    )
}

/// The deployment floor flag as read at the call: the one env reader, malformed included.
fn deployment_floor_env() -> Option<String> {
    std::env::var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG).ok()
}

/// The floor every duty reads: the deployment flag and the persisted floor, whichever is higher.
///
/// The deployment flag is read at the call, as before; the persisted floor is this process's
/// atomic, restored at boot and raised by a production pin write. The entry trust, grant
/// admission, control facts, enrollment, revocations and the entry door all read this one seam.
pub(crate) fn process_min_epoch() -> u64 {
    #[cfg(test)]
    let _gate = floor_read_gate();
    let env = deployment_floor_env();
    process_floor_from(env.as_deref(), persisted_floor())
}

/// The one lock for tests that read or move the process-wide pin.
///
/// The pin is a process global, so tests in different modules of this binary (the console's
/// control frames, the remote assertion doors) would otherwise race: one test's raise is
/// another's stale refusal. Test-only; no production path takes it.
#[cfg(test)]
pub(crate) static EPOCH_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Raises the persisted floor (and optionally the deployment flag) for one test and restores
/// both previous values when dropped.
///
/// It holds [`EPOCH_TEST_LOCK`] and the floor read gate for its whole life, so tests that set a
/// floor never race each other, a test that moves the process pin, or any test that reads
/// [`process_min_epoch`] concurrently; tests never install a global store and never depend on
/// execution order.
#[cfg(test)]
pub(crate) struct ProcessFloorGuard {
    /// Dropped before `_lock`: the read gate releases before the pin/floor lock.
    _write: std::sync::RwLockWriteGuard<'static, ()>,
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: u64,
    /// `Some` when the override also set the deployment flag; carries what to restore.
    previous_env: Option<Option<String>>,
}

#[cfg(test)]
impl Drop for ProcessFloorGuard {
    fn drop(&mut self) {
        PERSISTED_FLOOR.store(self.previous, Ordering::SeqCst);
        if let Some(previous) = &self.previous_env {
            match previous {
                Some(value) => {
                    std::env::set_var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG, value)
                }
                None => std::env::remove_var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG),
            }
        }
        FLOOR_OVERRIDE_OWNER.with(|owner| owner.set(false));
    }
}

#[cfg(test)]
fn floor_override_for_test(epoch: u64, env: Option<Option<&str>>) -> ProcessFloorGuard {
    let lock = EPOCH_TEST_LOCK
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let write = FLOOR_READ_GATE
        .write()
        .unwrap_or_else(|poison| poison.into_inner());
    let previous = PERSISTED_FLOOR.swap(epoch, Ordering::SeqCst);
    let previous_env = env.map(|value| {
        let previous = deployment_floor_env();
        match value {
            Some(value) => {
                std::env::set_var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG, value)
            }
            None => std::env::remove_var(crate::entry::subkey::ENTRY_SUBKEY_MIN_EPOCH_FLAG),
        }
        previous
    });
    FLOOR_OVERRIDE_OWNER.with(|owner| owner.set(true));
    ProcessFloorGuard {
        _write: write,
        _lock: lock,
        previous,
        previous_env,
    }
}

/// Set the process's persisted floor for one test; drop the guard to restore the previous value.
#[cfg(test)]
pub(crate) fn process_floor_for_test(epoch: u64) -> ProcessFloorGuard {
    floor_override_for_test(epoch, None)
}

/// Set both the persisted floor and the deployment env floor for one test; drop the guard to
/// restore both previous values.
#[cfg(test)]
pub(crate) fn process_floor_with_env_for_test(epoch: u64, env: Option<&str>) -> ProcessFloorGuard {
    floor_override_for_test(epoch, Some(env))
}

fn pin_state() -> &'static Mutex<Option<WorkspacePin>> {
    EPOCH_PIN.get_or_init(|| Mutex::new(None))
}

/// Seed the boot's pin from the verified enrollment credential at channel open.
pub(crate) fn seed_pin(pin: WorkspacePin) {
    *pin_state().lock().expect("the epoch pin") = Some(pin);
}

/// The current pin, copied out so a check never holds a lock across a decision.
pub(crate) fn current_pin() -> Option<WorkspacePin> {
    pin_state().lock().expect("the epoch pin").clone()
}

/// Apply a verified control-state fact to the boot's pin. Silent on a mismatch or replay.
pub(crate) fn raise_pin(workspace: &str, epoch: u64, now_ms: u64) -> bool {
    let mut pin = pin_state().lock().expect("the epoch pin");
    let moved = raise(&mut pin, workspace, epoch, now_ms).unwrap_or(false);
    if moved {
        persist_move(&pin, now_ms);
    }
    moved
}

/// Confirm the boot's pin from a signed control fact. Silent on a mismatch or replay.
pub(crate) fn confirm_pin(workspace: &str, epoch: u64, now_ms: u64) -> bool {
    let mut pin = pin_state().lock().expect("the epoch pin");
    let moved = confirm(&mut pin, workspace, epoch, now_ms).unwrap_or(false);
    if moved {
        persist_move(&pin, now_ms);
    }
    moved
}

/// Admit one credential epoch against the boot's pin and, when it is a higher signed fact, raise
/// and confirm the pin to it in the same lock: the pin cannot move between the check and the raise.
///
/// This is the one admission the grant doors call. A caller that holds a copy of the pin (the
/// principal door) keeps its own outcome path instead.
pub(crate) fn admit_credential_epoch(
    grant_epoch: u64,
    enforce_confirm: bool,
    now_ms: u64,
) -> Result<(), EpochRefusal> {
    let mut pin = pin_state().lock().expect("the epoch pin");
    admit_epoch(grant_epoch, pin.as_ref(), enforce_confirm)?;
    let Some((workspace, pinned)) = pin
        .as_ref()
        .map(|pin| (pin.workspace().to_owned(), pin.grant_epoch()))
    else {
        return Ok(());
    };
    if grant_epoch > pinned {
        raise(&mut pin, &workspace, grant_epoch, now_ms)
            .expect("the fact names the pinned workspace");
        persist_move(&pin, now_ms);
    }
    Ok(())
}

/// The production pin store installed by the boot: absent in unit tests and before the boot.
static PIN_STORE: OnceLock<PinStore> = OnceLock::new();

/// The test-only pin store override: [`global_store`] reads it first so a test can prove the
/// production `confirm_pin`/`raise_pin` persistence path writes the pin file without installing
/// the process-wide [`PIN_STORE`] once for the whole test binary. Callers hold
/// [`EPOCH_TEST_LOCK`] and clear it through [`TestPinStoreGuard`].
#[cfg(test)]
static TEST_PIN_STORE: Mutex<Option<PinStore>> = Mutex::new(None);

/// Clears a [`pin_store_for_test`] override on drop.
#[cfg(test)]
pub(crate) struct TestPinStoreGuard;

#[cfg(test)]
impl Drop for TestPinStoreGuard {
    fn drop(&mut self) {
        *TEST_PIN_STORE
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = None;
    }
}

/// Route the production pin-write wrappers to `data`'s pin store for one test's lifetime.
#[cfg(test)]
pub(crate) fn pin_store_for_test(data: &Path, identity: Identity) -> TestPinStoreGuard {
    *TEST_PIN_STORE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(PinStore::new(data, identity));
    TestPinStoreGuard
}

/// The last production pin write failure, as its closed code; cleared by the next successful
/// production write. Fieldless: no workspace, epoch or path. Tests never install a global store,
/// so no unit test can set this.
static PIN_PERSIST_DEGRADED: Mutex<Option<&'static str>> = Mutex::new(None);

/// The production pin store, when the boot installed one.
fn global_store() -> Option<PinStore> {
    #[cfg(test)]
    if let Some(store) = TEST_PIN_STORE
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
    {
        return Some(store);
    }
    PIN_STORE.get().cloned()
}

/// The closed code of the last production pin write failure, if any.
///
/// `/api/health` and `/api/status` read this to degrade to 503 (`pin: <code>`) while the
/// in-memory pin and floor stay moved; the next successful production write clears it.
pub(crate) fn pin_persist_degraded() -> Option<&'static str> {
    *PIN_PERSIST_DEGRADED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
}

fn set_pin_persist_degraded(code: &'static str) {
    *PIN_PERSIST_DEGRADED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = Some(code);
}

fn clear_pin_persist_degraded() {
    *PIN_PERSIST_DEGRADED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = None;
}

/// Persist a moved production pin: raise the process floor first, then write the file.
///
/// Only a boot-installed store (production) persists; every unit test has none, so the
/// production wrappers stay memory-only there. A failed write is never rolled back in memory:
/// the floor stays raised, degraded health names the closed code, and a restart is expected to
/// run with the env floor set until the file can be written (O4 runbook / D12).
fn persist_move(pin: &Option<WorkspacePin>, now_ms: u64) {
    let Some(store) = global_store() else {
        return;
    };
    let Some(current) = pin.as_ref() else {
        return;
    };
    set_persisted_floor(current.grant_epoch());
    match store.record(current, now_ms) {
        Ok(()) => clear_pin_persist_degraded(),
        Err(error) => {
            set_pin_persist_degraded(error.code());
            eprintln!(
                "summrise-device: the workspace pin was not persisted: {}",
                error.code()
            );
        }
    }
}

/// What a boot's pin load produced: the in-memory pin (if any) and the persisted floor to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SeededPin {
    pub(crate) pin: Option<WorkspacePin>,
    pub(crate) floor: u64,
}

/// Read the pin file and merge it with the verified enrollment credential, without touching any
/// process global.
///
/// The D8 rules:
/// - a same-workspace file merges monotonically into the credential: a higher credential epoch
///   is adopted, a higher file epoch raises the pin and restores its confirmation;
/// - a file for another workspace is ignored whole (neither its pin body nor its floor): the
///   credential's pin is final and, because the file differs, written back over it;
/// - a file with no credential contributes only its floor: the pin body stays today's legacy
///   `None` (no confirmation checks, no write);
/// - no file seeds the pin from the credential and writes nothing: the first write happens when
///   a fact raises, confirms or admits the pin, or when a reconnect merges a higher credential
///   in, or when a foreign-workspace file is replaced.
///
/// A same-workspace file whose pin already matches the final pin (workspace, epoch and
/// confirmation, ignoring `updated_at_ms`) is not rewritten; any difference rewrites it stamped
/// with `now_ms`. A corrupt or unverifiable file is returned as the typed error, and the boot
/// refuses to start (O4 default: fail closed; recovery text is on [`PinFileError`]).
pub(crate) fn load_or_seed(
    data: &Path,
    identity: &Identity,
    credential: Option<&WorkspacePin>,
    now_ms: u64,
) -> Result<SeededPin, PinFileError> {
    let file = load(data, &identity.verifying_key())?;
    let (final_pin, floor, write_back) = match (credential, file.as_ref()) {
        (Some(credential), Some(file)) => {
            if file.workspace == credential.workspace() {
                let mut merged = credential.clone();
                merged.merge_learned(&WorkspacePin::from_persisted(file.clone()));
                let floor = merged.grant_epoch();
                let matches = file.workspace == merged.workspace()
                    && file.grant_epoch == merged.grant_epoch()
                    && file.confirmed_at_ms == merged.confirmed_at_ms();
                (Some(merged), floor, !matches)
            } else {
                // Another workspace's file is ignored whole: no pin body, no floor. The
                // credential's pin replaces the file (self-healing rebind, never a brick).
                let floor = credential.grant_epoch();
                (Some(credential.clone()), floor, true)
            }
        }
        (Some(credential), None) => {
            let floor = credential.grant_epoch();
            (Some(credential.clone()), floor, false)
        }
        (None, Some(file)) => (None, file.grant_epoch, false),
        (None, None) => (None, 0, false),
    };
    if write_back {
        if let Some(pin) = final_pin.as_ref() {
            store(data, identity, &pin.to_persisted(now_ms))?;
        }
    }
    Ok(SeededPin {
        pin: final_pin,
        floor,
    })
}

/// The production boot: load-or-seed, then install the process globals.
///
/// Installs the boot's pin, raises the persisted floor (never lowers it) and installs the one
/// production pin store the write wrappers use. Unit tests never call this. The identity file
/// may be minted by the caller's `identity::load_or_mint` on a first start; that is the same
/// identity the mesh link loads and the pin file is signed with.
pub(crate) fn boot_pin(
    data: &Path,
    identity: &Identity,
    credential: Option<&WorkspacePin>,
    now_ms: u64,
) -> Result<(), PinFileError> {
    let seeded = load_or_seed(data, identity, credential, now_ms)?;
    *pin_state().lock().expect("the epoch pin") = seeded.pin;
    set_persisted_floor(seeded.floor);
    let _ = PIN_STORE.set(PinStore::new(data, identity.clone()));
    Ok(())
}

/// Merge a learned pin into an explicit pin, persisting only when the pin actually moved.
///
/// Explicit surface for tests: no process global is touched. A foreign workspace, a lower epoch
/// or a replay returns `Ok(false)` without a write; a move records the new pin through `store`
/// and returns `Ok(true)`, or the typed I/O error while the in-memory pin stays moved.
pub(crate) fn merge_pin_with(
    pin: &mut Option<WorkspacePin>,
    store: &PinStore,
    learned: WorkspacePin,
    now_ms: u64,
) -> Result<bool, PinFileError> {
    let moved = match pin {
        None => {
            *pin = Some(learned);
            true
        }
        Some(current) => current.merge_learned(&learned),
    };
    if moved {
        store.record(pin.as_ref().expect("a move leaves a pin"), now_ms)?;
    }
    Ok(moved)
}

/// Why an explicit credential admission did not move the pin as asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinUpdateError {
    /// The credential epoch was refused by the pin: below it, or unconfirmed at an equal epoch.
    Refused(EpochRefusal),
    /// The credential was admitted and the pin moved, but the new pin could not be written.
    Persist(PinFileError),
}

impl fmt::Display for PinUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "{refusal}"),
            Self::Persist(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for PinUpdateError {}

/// Raise an explicit pin and persist the move through an explicit store.
///
/// No process global is touched. A foreign workspace or a non-raising replay returns `Ok(false)`
/// without a write; a move records the new pin and returns `Ok(true)`, or the typed I/O error
/// while the in-memory pin stays moved.
pub(crate) fn raise_pin_with(
    pin: &mut Option<WorkspacePin>,
    store: &PinStore,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinFileError> {
    let moved = match raise(pin, workspace, epoch, now_ms) {
        Ok(moved) => moved,
        Err(_) => return Ok(false),
    };
    if moved {
        store.record(pin.as_ref().expect("a move leaves a pin"), now_ms)?;
    }
    Ok(moved)
}

/// Confirm an explicit pin and persist the move through an explicit store.
///
/// No process global is touched. A mismatch or a replay that confirms nothing returns
/// `Ok(false)` without a write; a move records the new pin and returns `Ok(true)`, or the typed
/// I/O error while the in-memory pin stays moved.
pub(crate) fn confirm_pin_with(
    pin: &mut Option<WorkspacePin>,
    store: &PinStore,
    workspace: &str,
    epoch: u64,
    now_ms: u64,
) -> Result<bool, PinFileError> {
    let moved = match confirm(pin, workspace, epoch, now_ms) {
        Ok(moved) => moved,
        Err(_) => return Ok(false),
    };
    if moved {
        store.record(pin.as_ref().expect("a move leaves a pin"), now_ms)?;
    }
    Ok(moved)
}

/// Admit one credential epoch against an explicit pin and persist a raise it causes.
///
/// No process global is touched. A refusal is `PinUpdateError::Refused`; an admitted raise that
/// cannot be written is `PinUpdateError::Persist` while the in-memory pin stays raised.
pub(crate) fn admit_credential_epoch_with(
    pin: &mut Option<WorkspacePin>,
    store: &PinStore,
    grant_epoch: u64,
    enforce_confirm: bool,
    now_ms: u64,
) -> Result<bool, PinUpdateError> {
    admit_epoch(grant_epoch, pin.as_ref(), enforce_confirm).map_err(PinUpdateError::Refused)?;
    let Some((workspace, pinned)) = pin
        .as_ref()
        .map(|pin| (pin.workspace().to_owned(), pin.grant_epoch()))
    else {
        return Ok(false);
    };
    if grant_epoch <= pinned {
        return Ok(false);
    }
    raise(pin, &workspace, grant_epoch, now_ms).expect("the fact names the pinned workspace");
    store
        .record(pin.as_ref().expect("a move leaves a pin"), now_ms)
        .map_err(PinUpdateError::Persist)?;
    Ok(true)
}

/// Merge a verified credential into the boot's pin monotonically (a channel reconnect).
///
/// `None` seeds the pin; a `Some` pin keeps its confirmation and never moves to a lower epoch or
/// another workspace. Before the boot installs a pin store (all unit tests) this moves memory
/// only; once the store is installed, a move is also persisted (floor first, then the file; a
/// failed write degrades health and never rolls the pin back).
pub(crate) fn merge_pin(learned: WorkspacePin) -> bool {
    let mut pin = pin_state().lock().expect("the epoch pin");
    let moved = match pin.as_mut() {
        None => {
            *pin = Some(learned);
            true
        }
        Some(current) => current.merge_learned(&learned),
    };
    if moved {
        persist_move(&pin, crate::http::now_ms().max(0) as u64);
    }
    moved
}
