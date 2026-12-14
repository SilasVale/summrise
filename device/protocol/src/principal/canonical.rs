//! The canonical JSON both ends of a holder proof hash: object keys sorted, arrays kept in
//! order, no whitespace.
//!
//! Split from `principal.rs` (sixth cut, the last). `super::*` brings the parent imports.

use super::*;

/// The canonical JSON both ends of a holder proof hash: object keys sorted, no whitespace.
///
/// Two writers must agree on the bytes or every proof fails verification, so the rule is stated
/// here rather than left to a serializer's defaults:
///
/// * object members are ordered by key, compared as UTF-8 bytes (ASCII keys, the only ones this
///   wire has, compare identically in JavaScript);
/// * arrays keep their order - they are data, not sets;
/// * no whitespace is written;
/// * scalars use serde_json's spelling. Integers are exact; a proof should carry no floats,
///   because JSON has no single spelling for them across languages.
pub fn canonical_json(value: Value) -> String {
    sorted(value).to_string()
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys: Vec<String> = object.keys().cloned().collect();
            keys.sort();
            let mut ordered = Map::new();
            for key in keys {
                let member = object.get(&key).cloned().expect("a key from this object");
                ordered.insert(key, sorted(member));
            }
            Value::Object(ordered)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        scalar => scalar,
    }
}
