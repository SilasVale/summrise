//! The fixture's `cases` key order.
//!
//! `serde_json`'s default map is a `BTreeMap`, so a plain `Value` loses the
//! order the fixture was written in, and the rules walk `cases` in file order
//! (the mjs script's `Object.keys`). The order is read here explicitly rather
//! than by enabling `preserve_order`, which is process-global and would change
//! JSON key order for every other crate in the workspace.

use super::*;

/// The fixture's `cases` keys in file order.
///
/// `serde_json`'s default `Map` is a `BTreeMap`, so a plain `Value` loses the
/// order objects were written in. The 25 rules walk `cases` in file order (the
/// JS `Object.keys` order the mjs script uses), so that order is read here
/// explicitly instead of depending on the `preserve_order` feature: that
/// feature is process-global and would silently change JSON key order for
/// every other crate built in the same workspace.
#[derive(Default)]
struct CaseOrder(Vec<String>);

impl<'de> serde::Deserialize<'de> for CaseOrder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderVisitor;
        impl<'de> serde::de::Visitor<'de> for OrderVisitor {
            type Value = CaseOrder;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object of cases")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<CaseOrder, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, _)) = map.next_entry::<String, Value>()? {
                    keys.push(key);
                }
                Ok(CaseOrder(keys))
            }
        }
        deserializer.deserialize_map(OrderVisitor)
    }
}

#[derive(serde::Deserialize)]
struct FixtureOrder {
    #[serde(default)]
    cases: CaseOrder,
}

/// Read the `cases` key order out of the fixture text; `None` when the text is
/// not an object (the rules then walk the parsed `Value` as before).
pub(super) fn case_order(text: &str) -> Option<Vec<String>> {
    serde_json::from_str::<FixtureOrder>(text)
        .ok()
        .map(|fixture| fixture.cases.0)
}
