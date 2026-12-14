//! The CDP reply parsers: typed fields out of a JSON result.
//!
//! A pure move from `browse/cdp.rs`: [`string_field`] is the required-field
//! reader that names the method in its error, [`nested_string`] and
//! [`nested_opt_string`] read Chrome's `{ "value": ... }` wrappers, and
//! [`parse_box`] turns a reported bounds object into an [`AxBox`]. They are
//! `pub(super)` and re-exported by the parent for the client that calls them.

use serde_json::Value;

use super::{AxBox, CdpError};

pub(super) fn string_field(result: &Value, field: &str, method: &str) -> Result<String, CdpError> {
    result
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CdpError::Protocol {
            method: method.to_owned(),
            message: format!("the reply had no {field}"),
        })
}

pub(super) fn nested_string(entry: &Value, field: &str) -> String {
    entry
        .get(field)
        .and_then(|value| value.get("value").or(Some(value)))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(super) fn nested_opt_string(entry: &Value, field: &str) -> Option<String> {
    entry
        .get(field)
        .and_then(|value| value.get("value").or(Some(value)))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

pub(super) fn parse_box(value: Option<&Value>) -> Option<AxBox> {
    let value = value?;
    let number = |key: &str| value.get(key).and_then(Value::as_f64);
    Some(AxBox {
        x: number("x")?,
        y: number("y")?,
        width: number("width")?,
        height: number("height")?,
    })
}
