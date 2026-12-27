//! The bounded set of `wait: false` worker threads: the slot map, the reservations that promise a
//! slot before its thread exists, and the shared child slot a worker and a shutdown drain both reach.

use std::collections::HashMap;
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::thread;

use super::lock;
use super::process::ProcessTree;

/// The one place a child stays reachable from outside its worker. `exec_with_key` puts the
/// `(pid, Child, ProcessTree)` in before the worker starts; the worker borrows it through this
/// lock for each child operation, and a shutdown drain can kill and reap the same tree without
/// owning the worker. Whoever holds the lock owns the next child operation, so no two threads wait
/// on one `Child` at the same time. The tree handle is what turns a kill on Windows into a Job
/// Object termination (`TerminateJobObject`) instead of a `taskkill` process.
pub(super) type ChildSlot = Arc<Mutex<Option<(u32, Child, ProcessTree)>>>;

/// The device's bounded set of `wait: false` worker threads. A clone shares the one slot map, so
/// the worker that finished and the shutdown drain see the same registrations.
pub(super) struct WorkerRegistry {
    pub(super) slots: Arc<Mutex<WorkerSlots>>,
    pub(super) max_workers: usize,
}

/// The registry's one guarded state: registered workers plus the slots promised to workers that are
/// being spawned right now. Both counts live under one lock, so capacity is decided exactly once.
#[derive(Default)]
pub(super) struct WorkerSlots {
    pub(super) handles: HashMap<String, thread::JoinHandle<()>>,
    /// Slots promised by [`WorkerRegistry::try_reserve`] before the thread that will hold them exists.
    pub(super) reserved: usize,
}

/// Why a worker could not be reserved. No path, pid or request fact is carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegisterError {
    /// Every slot is held by a still-live worker or promised to one being spawned.
    Full,
}

impl WorkerRegistry {
    pub(super) fn new(max_workers: usize) -> WorkerRegistry {
        WorkerRegistry {
            slots: Arc::new(Mutex::new(WorkerSlots::default())),
            max_workers,
        }
    }

    /// Promise one worker slot before any thread is created. Ended threads are reaped first so a
    /// finished run can never hold a slot. A full registry answers `Full` without spawning
    /// anything, so the caller can refuse with no worker that might run the command anyway.
    pub(super) fn try_reserve(&self) -> Result<Reservation<'_>, RegisterError> {
        let mut slots = lock(&self.slots);
        slots.handles.retain(|_, handle| !handle.is_finished());
        if slots.handles.len() + slots.reserved >= self.max_workers {
            return Err(RegisterError::Full);
        }
        slots.reserved += 1;
        Ok(Reservation {
            registry: self,
            committed: false,
        })
    }

    /// Turn one reservation into a registered worker. The reservation already proved capacity, so
    /// this cannot be refused; a worker that ended between spawn and here is joined instead of
    /// being stored as a finished handle.
    pub(super) fn commit(&self, id: String, handle: thread::JoinHandle<()>) {
        let mut slots = lock(&self.slots);
        slots.reserved -= 1;
        if handle.is_finished() {
            drop(slots);
            let _ = handle.join();
        } else {
            slots.handles.insert(id, handle);
        }
    }

    /// Give one promised slot back without registering a worker.
    pub(super) fn release(&self) {
        lock(&self.slots).reserved -= 1;
    }

    /// Take one worker out by id, if it is still registered. A worker calls this on itself when
    /// it ends so an ended run is never held by the registry.
    pub(super) fn take(&self, id: &str) -> Option<thread::JoinHandle<()>> {
        lock(&self.slots).handles.remove(id)
    }

    /// Take every registered worker, leaving the registry empty for the next boot phase.
    pub(super) fn take_all(&self) -> Vec<(String, thread::JoinHandle<()>)> {
        let mut slots = lock(&self.slots);
        std::mem::take(&mut slots.handles).into_iter().collect()
    }
}

/// One worker slot promised by [`WorkerRegistry::try_reserve`] before its thread exists. Dropping it
/// uncommitted gives the slot back, so every failed spawn path releases exactly one promise.
pub(super) struct Reservation<'a> {
    registry: &'a WorkerRegistry,
    committed: bool,
}

impl Reservation<'_> {
    /// Register the spawned worker under the promised slot.
    pub(super) fn commit(mut self, id: String, handle: thread::JoinHandle<()>) {
        self.registry.commit(id, handle);
        self.committed = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.registry.release();
        }
    }
}
