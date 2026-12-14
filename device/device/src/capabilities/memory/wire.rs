//! The memory capability's wire types: an entry, a journal line and an export.
//!
//! Split out of `capabilities::memory` as a pure move; the parent re-exports the types so
//! `capabilities::memory::{Entry, Export, Op, Record}` keep working.

use serde::{Deserialize, Serialize};

/// What `export` returns: the live entries as JSONL, how many whole lines they are, and whether the
/// cap cut the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    /// The live entries, newest first, ending on a newline unless the store is empty.
    pub text: String,
    /// Whole lines in [`Export::text`].
    pub entries: usize,
    /// The live entries were larger than the cap and `text` is a prefix.
    pub truncated: bool,
    /// The size of all live entries, so a caller can see what it did not get.
    pub total_bytes: usize,
}

/// One remembered fact, and the name a later operation uses to refer to it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The entry's name: minted by an append, derived for a legacy line. It belongs to the journal
    /// record rather than to the payload, so an append's `entry` object does not repeat it.
    #[serde(default)]
    pub id: String,
    /// The entry's text.
    pub text: String,
    /// Free-form tags; a search matches them as well as the text.
    pub tags: Vec<String>,
}

/// What a journal line does to the entry it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    /// A new entry.
    Append,
    /// A new version of an existing entry, at this line's position in the journal.
    Update,
    /// A tombstone: the named entry is no longer live.
    Delete,
}

/// One line of the journal.
///
/// The id is at this level, not inside `entry`, because it is what the operation names; the payload
/// keeps the pre-journal `{"text","tags"}` shape. An append or update carries an id and an entry, a
/// delete carries an id alone.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Record {
    /// What the line does.
    pub op: Op,
    /// The entry the line names.
    pub id: Option<String>,
    /// The entry an append or update writes; a delete carries none.
    pub entry: Option<Entry>,
}

/// The entry half of a journal line: the record already carries the id, so the payload omits it.
#[derive(Serialize)]
struct Payload<'a> {
    text: &'a str,
    tags: &'a [String],
}

// Serde's `tag` container attribute is an enum attribute; on a struct it emits a second `op` key.
// This impl is what keeps the record's shape the design names: op, then the optional id, then the
// optional payload, with the payload's id only at the record level.
impl Serialize for Record {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;

        let mut record = serializer.serialize_struct("Record", 3)?;
        record.serialize_field("op", &self.op)?;
        if let Some(id) = &self.id {
            record.serialize_field("id", id)?;
        }
        if let Some(entry) = &self.entry {
            record.serialize_field(
                "entry",
                &Payload {
                    text: &entry.text,
                    tags: &entry.tags,
                },
            )?;
        }
        record.end()
    }
}
