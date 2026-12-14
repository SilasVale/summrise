//! The state document itself: reading it (an absent file is a fresh document, never an error),
//! writing it atomically, and recording that an update check ran.

use std::fs;
use std::io::{self, Write};

use summrise_core::{State, UpdateCheck, UpdateCheckTrigger};

use crate::update::ReasonKind;

use super::{
    append_update_event, Store, StoreError, UpdateEvent, UpdateEventName, UpdateEventOutcome,
};

impl Store {
    /// Read the state document, or a fresh one when there is no file yet.
    ///
    /// Only `state.json` is opened. A `.tmp` left by a write that never reached its rename describes
    /// a document that was never committed, so it is not state — treating it as state is how a
    /// half-written file becomes an answer.
    pub fn load(&self) -> Result<State, StoreError> {
        let path = self.state_path();
        match fs::read(&path) {
            Ok(bytes) => {
                let document = String::from_utf8(bytes).map_err(|_| {
                    StoreError::Corrupt(format!("{} is not valid UTF-8", path.display()))
                })?;
                State::parse(&document)
                    .map_err(|error| StoreError::Corrupt(format!("{}: {error}", path.display())))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(self.initial()),
            Err(error) => Err(StoreError::Io(error)),
        }
    }

    /// Replace the state document atomically.
    ///
    /// The bytes land in a random `.tmp` sibling, are flushed to disk, and are renamed over
    /// `state.json`. The rename is the commit point: before it the old document is the document,
    /// after it the new one is, and there is no instant where a reader sees part of either. The
    /// temporary is `create_new` under an unpredictable name, so a planted `<name>.tmp` link cannot
    /// redirect the write (NEW-8).
    pub fn save(&self, state: &State) -> io::Result<()> {
        fs::create_dir_all(&self.data)?;
        let (temporary, mut file) = crate::fsutil::create_new_sibling(&self.state_path())?;
        if let Err(error) = file
            .write_all(state.to_json().as_bytes())
            .and_then(|()| file.sync_all())
        {
            drop(file);
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        drop(file);
        if let Err(error) = fs::rename(&temporary, self.state_path()) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(())
    }

    /// Record that an update check started, and what asked for it, keeping every other fact.
    ///
    /// The state document is the app's one write; a check that finds nothing must not stage an
    /// artifact, write a sidecar or change a phase, but it must leave this one line. Without it a
    /// person cannot tell "it checked when it woke" from "it never checked at all".
    pub fn record_update_check(&self, at_ms: u64, trigger: UpdateCheckTrigger) -> io::Result<()> {
        let mut state = self
            .load()
            .map_err(|error| io::Error::other(error.to_string()))?;
        state.update.last_check = Some(UpdateCheck { at_ms, trigger });
        self.save(&state)?;
        // The check's own moment and the versions it was checking. No digest is measured here and
        // no call id exists: both stay null rather than being inferred from the trigger.
        let from = state.install.version.clone();
        let to = state
            .update
            .to
            .clone()
            .unwrap_or_else(|| state.install.version.clone());
        append_update_event(
            &self.data,
            &UpdateEvent {
                name: UpdateEventName::Check,
                ts_ms: at_ms,
                from: Some(&from),
                to: Some(&to),
                sha256: None,
                outcome: UpdateEventOutcome::Checked,
                reason_kind: ReasonKind::None,
            },
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{sample_state, store_in};
    use super::*;

    use crate::config::Release;
    use crate::test_support::TempDir;
    use summrise_core::SCHEMA_VERSION;

    use super::super::STATE_FILE;

    /// The legacy fixed temporary name a pre-NEW-8 write used. It is not written any more; the tests
    /// use it to prove a leftover from the old writer is ignored rather than mistaken for state.
    const LEGACY_TMP_FILE: &str = "state.json.tmp";

    #[test]
    fn a_saved_document_round_trips() {
        let dir = TempDir::new("round-trip");
        let (store, _) = store_in(&dir);
        let state = sample_state(&store);

        store.save(&state).expect("the document saves");
        let read = store.load().expect("the document loads");

        assert_eq!(read, state);
    }

    /// The recovery a torn document needs: the bytes are kept as evidence, and the next load starts
    /// from the document the install can rebuild instead of requiring an operator to delete a file.
    #[test]
    fn a_corrupt_document_is_quarantined_before_a_fresh_start() {
        let dir = std::env::temp_dir().join(format!("summrise-store-q-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = Store::new(&dir, &dir, Release::standalone());
        std::fs::write(store.state_path(), b"{broken").expect("write a torn document");

        let quarantined = store.quarantine_state().expect("the file is moved aside");
        assert!(quarantined.exists(), "the bytes are kept as evidence");
        assert!(
            !store.state_path().exists(),
            "the corrupt document is out of the way"
        );
        let fresh = store
            .load()
            .expect("a missing document starts from the install's facts");
        assert_eq!(fresh.install.dir, dir.display().to_string());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_corrupt_document_is_an_error_not_an_absent_file() {
        let dir = TempDir::new("corrupt");
        let (store, data) = store_in(&dir);
        std::fs::create_dir_all(&data).expect("the data directory is creatable");

        std::fs::write(data.join(STATE_FILE), "{ this is not a state document")
            .expect("the fixture is written");
        let error = store.load().expect_err("corrupt JSON is not a fresh start");
        assert!(
            matches!(error, StoreError::Corrupt(_)),
            "a parse failure is Corrupt, got {error:?}"
        );

        // A document from a future schema is refused for the same reason: this build cannot say
        // what its fields mean, and guessing is how a reader shows a confident wrong answer.
        let future = serde_json::json!({
            "schema": SCHEMA_VERSION + 1,
            "install": { "dir": "", "version": "", "channel": "" },
            "baseline": { "version": "", "sha256": "", "exe": "" },
            "service": { "state": "running", "pid": 1, "startedAt": "" },
            "lastVerdict": { "ts": "", "outcome": "ok", "detail": "" },
            "sessions": [],
            "update": { "phase": "idle", "to": null }
        });
        std::fs::write(data.join(STATE_FILE), future.to_string()).expect("the fixture is written");
        let error = store
            .load()
            .expect_err("an unknown schema is not this build's state");
        assert!(matches!(error, StoreError::Corrupt(_)));
    }

    #[test]
    fn a_leftover_temporary_file_is_never_read_as_state() {
        let dir = TempDir::new("leftover-tmp");
        let (store, data) = store_in(&dir);
        std::fs::create_dir_all(&data).expect("the data directory is creatable");
        std::fs::write(data.join(LEGACY_TMP_FILE), "half a document, never renamed")
            .expect("the leftover is written");

        let fresh = store
            .load()
            .expect("a leftover .tmp is not the state file and not an error");
        assert_eq!(fresh.schema, SCHEMA_VERSION);
        assert!(fresh.sessions.is_empty());

        let state = sample_state(&store);
        store.save(&state).expect("the document saves");
        assert_eq!(store.load().expect("the document loads"), state);
        assert!(
            data.join(LEGACY_TMP_FILE).exists(),
            "the save never writes the legacy fixed name, so it cannot remove or follow it"
        );
        let leftovers: Vec<String> = std::fs::read_dir(&data)
            .expect("the data directory is readable")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp") && name != LEGACY_TMP_FILE)
            .collect();
        assert!(
            leftovers.is_empty(),
            "the save renames its random temporary file away; leftovers: {leftovers:?}"
        );
    }

    #[test]
    fn a_temporary_file_never_shadows_a_valid_document() {
        let dir = TempDir::new("shadow");
        let (store, data) = store_in(&dir);
        let state = sample_state(&store);
        store.save(&state).expect("the document saves");
        std::fs::write(data.join(LEGACY_TMP_FILE), "a newer half-write")
            .expect("the fixture is written");

        assert_eq!(
            store.load().expect("the state file is read, not the tmp"),
            state
        );
    }

    #[test]
    fn saving_creates_the_data_directory() {
        let dir = TempDir::new("mkdir");
        let data = dir.join("nested").join("data");
        let store = Store::new(dir.join("install"), &data, Release::standalone());
        let state = sample_state(&store);

        store.save(&state).expect("the document saves");

        assert!(data.join(STATE_FILE).is_file());
    }
}
