//! The bounded answer of Directory v1: the in-scope registrations, never a foreign entry.
//!
//! Split from `directory.rs` so the registration/query half owns the wire entries and this
//! half owns the answer built from them: filtering to the entries that answer a query, then
//! capping the list with `truncated` saying a longer one was cut.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::{version, DirectoryError, DirectoryQuery, DirectoryRegistration, DIRECTORY_VERSION};

/// The most candidates one [`DirectoryResolution`] carries. More than this is ambiguity, and it
/// is truncated - the same value as [`crate::MAX_RESOLVE_HOLDERS`] by ruling, but a distinct
/// constant: this cap is its own semantic bound, not the resolve reply's alias.
pub const MAX_DIRECTORY_CANDIDATES: usize = 10;

/// Cut `candidates` to [`MAX_DIRECTORY_CANDIDATES`], keeping the first entries in their given
/// order; the flag says a longer list was cut. Exactly at the cap is not truncated.
pub(crate) fn cap_candidates(
    mut candidates: Vec<DirectoryRegistration>,
) -> (Vec<DirectoryRegistration>, bool) {
    let truncated = candidates.len() > MAX_DIRECTORY_CANDIDATES;
    candidates.truncate(MAX_DIRECTORY_CANDIDATES);
    (candidates, truncated)
}

/// The bounded answer to one query: the in-scope registrations, never a foreign entry.
///
/// An empty `candidates` is the unknown answer - nothing in scope, including every
/// cross-workspace and stale entry the directory held - so the answer never discloses another
/// workspace's nodes or distinguishes why an entry was dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirectoryResolution {
    /// The shape's version; [`DIRECTORY_VERSION`] for a validated value.
    pub v: u8,
    /// The registrations that answer the query, at most [`MAX_DIRECTORY_CANDIDATES`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<DirectoryRegistration>,
    /// Whether more candidates existed than [`MAX_DIRECTORY_CANDIDATES`].
    pub truncated: bool,
}

impl DirectoryResolution {
    /// Nothing in scope: also every cross-workspace-only and stale-only answer.
    pub fn unknown() -> DirectoryResolution {
        DirectoryResolution {
            v: DIRECTORY_VERSION,
            candidates: Vec::new(),
            truncated: false,
        }
    }

    /// Answer `query` from `registrations`: keep only the entries
    /// [`DirectoryRegistration::validate_against`] accepts, in their given order, capped at
    /// [`MAX_DIRECTORY_CANDIDATES`] with `truncated` saying a longer list was cut.
    pub fn resolve(
        query: &DirectoryQuery,
        registrations: impl IntoIterator<Item = DirectoryRegistration>,
    ) -> DirectoryResolution {
        let answering: Vec<DirectoryRegistration> = registrations
            .into_iter()
            .filter(|registration| registration.validate_against(query).is_ok())
            .collect();
        let (candidates, truncated) = cap_candidates(answering);
        DirectoryResolution {
            v: DIRECTORY_VERSION,
            candidates,
            truncated,
        }
    }

    /// The shape's own rules: the list is never longer than the cap, and `truncated` holds only
    /// on a full list.
    fn validate(&self) -> Result<(), DirectoryError> {
        if self.v != DIRECTORY_VERSION
            || self.candidates.len() > MAX_DIRECTORY_CANDIDATES
            || (self.truncated && self.candidates.len() != MAX_DIRECTORY_CANDIDATES)
        {
            return Err(DirectoryError::Malformed);
        }
        Ok(())
    }

    /// Read an answer, re-applying every rule, including each candidate's own.
    pub fn from_value(value: &Value) -> Result<DirectoryResolution, DirectoryError> {
        let object = value.as_object().ok_or(DirectoryError::Malformed)?;
        let v = version(object)?;
        let candidates = match object.get("candidates") {
            None => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(DirectoryRegistration::from_value)
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(DirectoryError::Malformed),
        };
        let truncated = match object.get("truncated") {
            None => false,
            Some(Value::Bool(truncated)) => *truncated,
            _ => return Err(DirectoryError::Malformed),
        };
        let resolution = DirectoryResolution {
            v,
            candidates,
            truncated,
        };
        resolution.validate()?;
        Ok(resolution)
    }

    /// Whether nothing answered the query.
    pub fn is_unknown(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Whether this build knows the shape's version.
    pub fn understood(&self) -> bool {
        self.v == DIRECTORY_VERSION
    }
}

impl<'de> Deserialize<'de> for DirectoryResolution {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        DirectoryResolution::from_value(&value).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{DirectoryError, DirectoryQuery, DirectoryRegistration, DIRECTORY_VERSION};
    use super::{cap_candidates, DirectoryResolution, MAX_DIRECTORY_CANDIDATES};
    use crate::service::ServiceName;

    fn workspace(fill: char) -> String {
        fill.to_string().repeat(32)
    }

    fn hex_id(fill: char) -> String {
        fill.to_string().repeat(64)
    }

    fn service() -> ServiceName {
        ServiceName::parse("terminal").expect("valid")
    }

    fn other_service() -> ServiceName {
        ServiceName::parse("browser").expect("valid")
    }

    fn registration(
        workspace_fill: char,
        epoch: u64,
    ) -> Result<DirectoryRegistration, DirectoryError> {
        DirectoryRegistration::new(
            &workspace(workspace_fill),
            &hex_id('1'),
            service(),
            &hex_id('2'),
            epoch,
        )
    }

    fn query(workspace_fill: char, epoch: u64) -> Result<DirectoryQuery, DirectoryError> {
        DirectoryQuery::new(&workspace(workspace_fill), service(), epoch)
    }

    fn entry(node: usize) -> DirectoryRegistration {
        DirectoryRegistration::new(
            &workspace('a'),
            &format!("{node:064x}"),
            service(),
            &hex_id('2'),
            1,
        )
        .expect("valid")
    }

    #[test]
    fn resolution_keeps_only_the_entries_that_answer() {
        let asking = query('a', 2).expect("valid");
        let mine = registration('a', 2).expect("valid");
        let newer = registration('a', 5).expect("valid");
        let foreign = registration('b', 9).expect("valid");
        let stale = registration('a', 1).expect("valid");
        let wrong_service = DirectoryRegistration::new(
            &workspace('a'),
            &hex_id('1'),
            other_service(),
            &hex_id('2'),
            9,
        )
        .expect("valid");

        let answer = DirectoryResolution::resolve(
            &asking,
            [foreign, stale, mine.clone(), wrong_service, newer.clone()],
        );
        assert_eq!(answer.candidates, vec![mine, newer]);
        assert!(!answer.truncated);
        assert!(!answer.is_unknown());
    }

    #[test]
    fn resolution_is_unknown_when_nothing_answers() {
        let asking = query('a', 2).expect("valid");
        let foreign_only =
            DirectoryResolution::resolve(&asking, [registration('b', 9).expect("valid")]);
        assert!(
            foreign_only.is_unknown(),
            "a foreign entry reads as unknown"
        );
        assert!(DirectoryResolution::unknown().is_unknown());

        let value = serde_json::to_value(&foreign_only).expect("serializes");
        assert!(value.get("candidates").is_none(), "empty omits the member");
        assert_eq!(
            serde_json::from_value::<DirectoryResolution>(value).expect("deserializes"),
            foreign_only
        );
    }

    #[test]
    fn resolution_caps_candidates_and_says_so() {
        let asking = query('a', 1).expect("valid");
        let many: Vec<DirectoryRegistration> = (0..MAX_DIRECTORY_CANDIDATES + 3)
            .map(|index| {
                DirectoryRegistration::new(
                    &workspace('a'),
                    &format!("{index:064x}"),
                    service(),
                    &hex_id('2'),
                    1,
                )
                .expect("valid")
            })
            .collect();
        let answer = DirectoryResolution::resolve(&asking, many);
        assert_eq!(answer.candidates.len(), MAX_DIRECTORY_CANDIDATES);
        assert!(answer.truncated);
        assert_eq!(answer.validate(), Ok(()));

        let value = serde_json::to_value(&answer).expect("serializes");
        assert_eq!(
            serde_json::from_value::<DirectoryResolution>(value).expect("deserializes"),
            answer
        );
    }

    #[test]
    fn a_read_resolution_revalidates_truncation_and_candidates() {
        let entry = serde_json::to_value(registration('a', 1).expect("valid")).expect("serializes");
        let lying = json!({ "v": DIRECTORY_VERSION, "candidates": [entry], "truncated": true });
        assert_eq!(
            DirectoryResolution::from_value(&lying),
            Err(DirectoryError::Malformed),
            "truncated on a short list is malformed"
        );

        let mut bad_entry =
            serde_json::to_value(registration('a', 1).expect("valid")).expect("serializes");
        bad_entry["epoch"] = json!(0);
        let bad = json!({ "v": DIRECTORY_VERSION, "candidates": [bad_entry], "truncated": false });
        assert_eq!(
            DirectoryResolution::from_value(&bad),
            Err(DirectoryError::Malformed),
            "a candidate is revalidated as a registration"
        );
    }

    #[test]
    fn empty_stays_empty_and_untruncated() {
        assert_eq!(cap_candidates(Vec::new()), (Vec::new(), false));
    }

    #[test]
    fn under_the_cap_is_kept_whole() {
        let entries = vec![entry(1), entry(2), entry(3)];
        assert_eq!(cap_candidates(entries.clone()), (entries, false));
    }

    #[test]
    fn exactly_at_the_cap_is_not_truncated() {
        let entries: Vec<DirectoryRegistration> =
            (0..MAX_DIRECTORY_CANDIDATES).map(entry).collect();
        let (kept, truncated) = cap_candidates(entries.clone());
        assert_eq!(kept, entries);
        assert!(!truncated);
    }

    #[test]
    fn past_the_cap_keeps_the_first_entries_and_says_so() {
        let entries: Vec<DirectoryRegistration> =
            (0..MAX_DIRECTORY_CANDIDATES + 3).map(entry).collect();
        let (kept, truncated) = cap_candidates(entries.clone());
        assert_eq!(kept, entries[..MAX_DIRECTORY_CANDIDATES]);
        assert!(truncated);
    }
}
