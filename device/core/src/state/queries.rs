//! The root document's own methods: parsing, serializing and recording a rollback.

use super::*;

impl State {
    /// Parse a state document, refusing anything this build does not understand.
    ///
    /// The version is read first and on its own, so a future document is refused as a future document
    /// instead of as a pile of unknown fields — the caller's next move ("upgrade the device") depends
    /// on that distinction.
    pub fn parse(document: &str) -> Result<State, StateError> {
        #[derive(Deserialize)]
        struct SchemaProbe {
            schema: u32,
        }

        let probe: SchemaProbe = serde_json::from_str(document).map_err(StateError::Invalid)?;
        if probe.schema != SCHEMA_VERSION {
            return Err(StateError::UnsupportedSchema);
        }

        serde_json::from_str(document).map_err(StateError::Invalid)
    }

    /// Write the document this crate accepts.
    ///
    /// One line: the file is a wire document written atomically and read by the API, not a file
    /// humans edit. Serialization cannot fail for this type, so the invariant is an `expect` rather
    /// than an error a caller would have nothing to do with.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a State is always serializable")
    }

    /// Remember one artifact the supervisor rolled back, newest last.
    ///
    /// The digest is the identity: recording the same artifact again is a no-op (an operator may
    /// retry it, and a restart may fold the same result in twice). The list is capped at
    /// [`MAX_ROLLED_BACK`] and the oldest entries are evicted, so a document that has survived many
    /// failures is still a bounded document.
    pub fn record_rolled_back(&mut self, artifact: RolledBackArtifact) {
        if self
            .rolled_back
            .iter()
            .any(|known| known.sha256.eq_ignore_ascii_case(&artifact.sha256))
        {
            return;
        }
        if self.rolled_back.len() >= MAX_ROLLED_BACK {
            let excess = self.rolled_back.len() + 1 - MAX_ROLLED_BACK;
            self.rolled_back.drain(..excess);
        }
        self.rolled_back.push(artifact);
    }
}
