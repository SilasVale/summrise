//! Status storage: what a device's own frames leave in the registry.
//!
//! These are the writers behind the host facts, the update story, the service-directory
//! registrations, the journal cursor and the first-gap claim. Each is guarded by the live channel
//! generation where a stale socket could otherwise speak for its replacement, and each stores an
//! observed fact or an honest absence - never a guess.
//!
//! The readers stay in [`super`]; this module owns only the storing.

use serde_json::Value;

use summrise_protocol::ServiceName;

use crate::audit::DeviceGapClaim;
use crate::workspace::WorkspaceId;

use super::{lock, ChannelRegistry, RetryNote};

impl ChannelRegistry {
    /// Record the host facts a device sent on its channel.
    pub(crate) fn announce_host(&self, device_id: &str, facts: serde_json::Value) {
        let caps: Vec<String> = facts
            .get("caps")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        self.announce_caps(device_id, caps);
        lock(&self.announced.hosts).insert(device_id.to_owned(), facts);
    }

    /// Record the update story a device sent in its host frame.
    ///
    /// The section is opaque here: the console does not rename its fields, fill in a missing one or
    /// decide what an outcome means. It holds the device's own words for the page, and the newest
    /// frame replaces the previous story whole. A frame without the section is not stored as an
    /// empty one — a device that sends nothing must read as "never said", not "said nothing".
    pub(crate) fn announce_update(&self, device_id: &str, update: serde_json::Value) {
        if update.is_object() {
            lock(&self.announced.updates).insert(device_id.to_owned(), update);
        }
    }

    /// Record which workspace owns a device's channel before any follow is served.
    ///
    /// Task 8 calls this with the owner resolved from `DeviceRegistry::get_for` at connect time;
    /// until then the legacy open path records this store's local sentinel instead. The map is
    /// small, in-process, and never serialized.
    // Task 8 wires the only production caller; until then the ownership tests exercise it.
    pub(crate) fn admit_for(&self, device_id: &str, workspace: &WorkspaceId) {
        lock(&self.state.owners).insert(device_id.to_owned(), *workspace);
    }

    /// Record the version a device announced on its channel URL.
    ///
    /// The version is metadata the device volunteers; a device that sends none simply has none, which
    /// the operator's list shows as unknown rather than guessing from the install.
    pub(crate) fn announce_version(&self, device_id: &str, version: &str) {
        lock(&self.announced.versions).insert(device_id.to_owned(), version.to_owned());
    }

    /// Record how the attempt before this channel ended.
    pub(crate) fn announce_retry(&self, device_id: &str, note: RetryNote) {
        lock(&self.announced.retries).insert(device_id.to_owned(), note);
    }

    /// Record the name the device announced on its channel URL, when the registry has none.
    pub(crate) fn announce_name(&self, device_id: &str, name: &str) {
        lock(&self.announced.names).insert(device_id.to_owned(), name.to_owned());
    }

    /// Record the capabilities a device announced in its host frame.
    pub(crate) fn announce_caps(&self, device_id: &str, caps: Vec<String>) {
        lock(&self.announced.caps).insert(device_id.to_owned(), caps);
    }

    /// Record the services a frame from `generation`'s channel registered.
    ///
    /// The live generation is the guard, like [`Self::record_frame`]'s: a frame racing in from a
    /// socket that has already been replaced cannot register for the replacement. A registration
    /// the directory's ceilings refuse is logged and changes nothing.
    pub(super) fn register_services(
        &self,
        device_id: &str,
        generation: u64,
        names: &[ServiceName],
    ) {
        // The live lock is held across the directory write so a replacement cannot slip between
        // "this generation is live" and "store its names": [`Self::open`] takes the same lock to
        // replace the channel and clear the row, so either this registration lands first (and the
        // open clears it) or the open lands first (and this returns).
        let live = lock(&self.state.live);
        match live.get(device_id) {
            Some(channel) if channel.generation == generation => {}
            _ => return,
        }
        // The row belongs to the workspace that owns the channel, recorded at connect from the
        // registry - never to a workspace the frame could name.
        let owner = lock(&self.state.owners)
            .get(device_id)
            .copied()
            .unwrap_or(self.local);
        if let Err(error) = lock(&self.directory).replace(&owner, device_id, names) {
            eprintln!("summrise-console: refused {device_id}'s service registration: {error:?}");
        }
    }

    /// Remember the last journal sequence a device pushed, so its next channel resumes after it.
    ///
    /// The sequence is monotonic, so a late frame from a replaced socket cannot move the cursor
    /// backwards.
    pub(super) fn record_event_seq(&self, device_id: &str, seq: u64) {
        let mut seqs = lock(&self.state.event_seqs);
        let entry = seqs.entry(device_id.to_owned()).or_insert(seq);
        if *entry < seq {
            *entry = seq;
        }
    }

    /// Claim a device-reported gap for one join generation, at most once.
    ///
    /// The live generation is the guard: a frame racing in from a socket that has been replaced
    /// cannot claim a gap for the new one. A second frame on the same socket cannot revise the
    /// first measurement, and a new join clears the old claim in [`Self::open`].
    pub(crate) fn record_channel_gap(&self, device_id: &str, generation: u64, gap_ms: u64) {
        let joined_at_ms = {
            let live = lock(&self.state.live);
            match live.get(device_id) {
                Some(channel) if channel.generation == generation => channel.joined_at_ms,
                _ => return,
            }
        };
        let mut claims = lock(&self.state.device_gaps);
        if claims
            .get(device_id)
            .is_some_and(|claim| claim.generation == generation)
        {
            return;
        }
        claims.insert(
            device_id.to_owned(),
            DeviceGapClaim {
                generation,
                gap_ms,
                joined_at_ms,
            },
        );
    }

    /// Note that a frame arrived on the channel `generation` opened.
    ///
    /// Any frame counts — a host report, an answer, a ping — because presence is transport-level:
    /// the device spoke, whatever it said. The generation is the guard: a replaced socket can still
    /// deliver a frame while it closes, and that frame must not prove the replacement alive.
    pub(super) fn record_frame(&self, device_id: &str, generation: u64) {
        let at = (self.now)();
        let mut live = lock(&self.state.live);
        let Some(channel) = live.get_mut(device_id) else {
            return;
        };
        if channel.generation != generation {
            return;
        }
        channel.last_frame_ms = Some(at);
        lock(&self.state.last_frames).insert(device_id.to_owned(), at);
    }
}
