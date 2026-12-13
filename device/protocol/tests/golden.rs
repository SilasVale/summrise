//! The wire's golden fixtures: each shape parses, and serializes back to the same value.
//!
//! A fixture is the contract a console and a device build against. If a field is renamed, omitted by
//! default, or made `null`, one of these fails before either side ships a wire the other cannot read.

use serde_json::Value;

#[path = "golden/holder_proof.rs"]
mod holder_proof;
#[path = "golden/principal.rs"]
mod principal;
#[path = "golden/resolve.rs"]
mod resolve;
#[path = "golden/route_grant.rs"]
mod route_grant;
#[path = "golden/token_scope.rs"]
mod token_scope;
#[path = "golden/wire.rs"]
mod wire;

fn fixture(name: &str) -> Value {
    let text =
        std::fs::read_to_string(format!("tests/fixtures/{name}")).expect("the fixture reads");
    serde_json::from_str(&text).expect("the fixture is JSON")
}

fn round_trip<T>(value: &Value) -> Value
where
    T: for<'de> serde::Deserialize<'de> + serde::Serialize,
{
    let parsed: T = serde_json::from_value(value.clone()).expect("the fixture parses");
    serde_json::to_value(parsed).expect("the value serializes")
}
