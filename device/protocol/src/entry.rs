//! The entry call: the operations a console may ask over its device channel, the entry op
//! constants and per-operation body ceilings, and the validators that close each operation's
//! inner body shape. Extracted from `lib.rs`; the reply and stream frame types stay there.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{is_lower_hex, AssertionEnvelope, ProofEnvelope, ServiceName};

/// The version of the entry call this build writes and reads.
pub const ENTRY_CALL_VERSION: u8 = 1;

/// The exchange operation: redeem an operator token or login code for an assertion.
pub const ENTRY_OP_EXCHANGE: &str = "auth.exchange";

/// The refresh operation: rotate a refresh credential into a fresh assertion.
pub const ENTRY_OP_REFRESH: &str = "auth.refresh";

/// The http request operation: carry one inner `entry.request.v1` page request.
pub const ENTRY_OP_HTTP_REQUEST: &str = "http.request";

/// The route grant operation: ask the control plane for one signed route to a target device.
///
/// The literal is dotted like its siblings (`auth.exchange`, `http.request`): the first segment
/// names the door family, the second the act. No underscore spelling exists anywhere in the entry
/// vocabulary, and this slice introduces none.
pub const ENTRY_OP_ROUTE_GRANT: &str = "route.grant";

/// The stream request operation: carry one inner `entry.request.v1` page request whose answer
/// arrives as a multi-frame [`EntryStreamFrame`] stream on the same frame id.
pub const ENTRY_OP_STREAM_REQUEST: &str = "stream.request";

/// The largest entry body one call may carry, before any allocation of its text.
pub const MAX_ENTRY_BODY_BYTES: usize = 64 * 1024;

/// The largest http entry request body one call may carry, as serialized inner text.
pub const MAX_ENTRY_HTTP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// The largest http entry reply body one reply may carry, as serialized inner text.
pub const MAX_ENTRY_HTTP_REPLY_BYTES: usize = 8 * 1024 * 1024;

/// The largest stream entry request body one call may carry, as serialized inner text.
///
/// Stream registration counts toward the device entry `MAX_IN_FLIGHT=16` cap whose truth
/// source is `device/device/src/console_entry.rs` (`MAX_IN_FLIGHT`); counting is enforced in
/// the device crate (delivery slice), and this crate defines no second numeric copy.
pub const MAX_ENTRY_STREAM_BODY_BYTES: usize = 2 * 1024 * 1024;

/// The largest one downstream stream frame may carry, measured as serialized text.
pub const MAX_ENTRY_STREAM_CHUNK_BYTES: usize = 2 * 1024 * 1024;

/// The largest one upstream stream frame may carry, measured as serialized text.
///
/// Same measure and value as [`MAX_ENTRY_STREAM_CHUNK_BYTES`] by ruling, but a distinct
/// constant: the upstream cap is its own semantic bound, not the downstream one's alias.
pub const MAX_ENTRY_STREAM_UP_BYTES: usize = 2 * 1024 * 1024;

/// One call the entry door makes to the control plane, carried on a [`Frame`].
///
/// This is the transport-neutral envelope: the entry never speaks the control plane's HTTP
/// itself, it asks over the device channel it already holds. The exchange and refresh
/// operations are bootstrap operations (see `c3-briefs.md` C3-3): a signed-in browser does
/// not need the control plane. The http operation carries an inner `entry.request.v1` body, and
/// the route operation carries an inner `entry.route.v1` ask (see
/// [`validate_route_grant_body`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryCall {
    /// The schema version; only [`ENTRY_CALL_VERSION`] is understood.
    pub v: u8,
    /// [`ENTRY_OP_EXCHANGE`], [`ENTRY_OP_REFRESH`], [`ENTRY_OP_HTTP_REQUEST`],
    /// [`ENTRY_OP_ROUTE_GRANT`] or [`ENTRY_OP_STREAM_REQUEST`].
    pub op: String,
    /// The operation's body, bounded by the per-operation limit for `op`.
    pub body: Value,
}

/// Why an entry call was refused before it reached an operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryCallError {
    /// The version is not one this build knows.
    UnsupportedVersion,
    /// The operation is not one this build serves.
    UnknownOp,
    /// The body is not an object, exceeds its per-operation limit, or breaks that
    /// operation's inner closed shape.
    Malformed,
}

impl EntryCall {
    /// The operations this build serves.
    pub const OPS: [&'static str; 5] = [
        ENTRY_OP_EXCHANGE,
        ENTRY_OP_REFRESH,
        ENTRY_OP_HTTP_REQUEST,
        ENTRY_OP_ROUTE_GRANT,
        ENTRY_OP_STREAM_REQUEST,
    ];

    /// One call of a known operation.
    pub fn new(op: &str, body: Value) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            op: op.to_owned(),
            body,
        }
    }

    /// Check the version, the operation and the bound before an operation reads the body.
    pub fn validate(&self) -> Result<(), EntryCallError> {
        if self.v != ENTRY_CALL_VERSION {
            return Err(EntryCallError::UnsupportedVersion);
        }
        if !Self::OPS.contains(&self.op.as_str()) {
            return Err(EntryCallError::UnknownOp);
        }
        let Some(object) = self.body.as_object() else {
            return Err(EntryCallError::Malformed);
        };
        let Some(max_body_bytes) = max_body_bytes(&self.op) else {
            return Err(EntryCallError::UnknownOp);
        };
        if serde_json::to_vec(object).map_or(true, |text| text.len() > max_body_bytes) {
            return Err(EntryCallError::Malformed);
        }
        if self.op == ENTRY_OP_HTTP_REQUEST {
            validate_http_request_body(object)?;
        }
        if self.op == ENTRY_OP_ROUTE_GRANT {
            validate_route_grant_body(object)?;
        }
        if self.op == ENTRY_OP_STREAM_REQUEST {
            validate_stream_request_body(object)?;
        }
        Ok(())
    }
}

fn max_body_bytes(op: &str) -> Option<usize> {
    match op {
        ENTRY_OP_EXCHANGE | ENTRY_OP_REFRESH | ENTRY_OP_ROUTE_GRANT => Some(MAX_ENTRY_BODY_BYTES),
        ENTRY_OP_HTTP_REQUEST => Some(MAX_ENTRY_HTTP_BODY_BYTES),
        ENTRY_OP_STREAM_REQUEST => Some(MAX_ENTRY_STREAM_BODY_BYTES),
        _ => None,
    }
}

fn validate_http_request_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 10] = [
        "schema",
        "method",
        "route",
        "path",
        "query",
        "headers",
        "body_b64",
        "assertion",
        "entry_device",
        "request_id",
    ];
    if object.len() != FIELDS.len() || FIELDS.iter().any(|field| !object.contains_key(*field)) {
        return Err(EntryCallError::Malformed);
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.request.v1" {
        return Err(EntryCallError::Malformed);
    }
    let method = string("method")?;
    if method.is_empty()
        || method.chars().count() > 16
        || !method
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(EntryCallError::Malformed);
    }
    if string("route")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    let path = string("path")?;
    if path.is_empty() || !path.starts_with('/') || path.len() > 2048 {
        return Err(EntryCallError::Malformed);
    }
    match object.get("query") {
        Some(Value::Null) => {}
        Some(Value::String(query)) if query.len() <= 8192 => {}
        _ => return Err(EntryCallError::Malformed),
    }
    match object.get("body_b64") {
        Some(Value::Null) | Some(Value::String(_)) => {}
        _ => return Err(EntryCallError::Malformed),
    }
    let headers = object
        .get("headers")
        .and_then(Value::as_object)
        .ok_or(EntryCallError::Malformed)?;
    if headers.len() > 32
        || headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
                || !value.is_string()
        })
        || serde_json::to_vec(headers).map_or(true, |text| text.len() > 8192)
    {
        return Err(EntryCallError::Malformed);
    }
    if string("assertion")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("entry_device")?, 64) {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("request_id")?, 32) {
        return Err(EntryCallError::Malformed);
    }
    Ok(())
}

/// The closed inner shape of one [`ENTRY_OP_STREAM_REQUEST`] body: the http ten fields plus
/// an optional `cursor`.
///
/// ```text
/// { "schema": "entry.request.v1", "method": ..., "route": ..., "path": ..., "query": ...,
///   "headers": ..., "body_b64": ..., "assertion": ..., "entry_device": ..., "request_id": ...,
///   "cursor"?: <u64 payload byte offset> }
/// ```
///
/// The field set is exactly the http request's ten fields, or those ten plus `cursor`
/// (length 10 or 11, never another count and never any other extra field). `cursor`, when
/// present, is the payload byte offset the stream resumes from and must be a `u64`: a
/// string, a negative or fractional number, or `null` is malformed. Every other field takes
/// the http body's own type and bounds, copied field for field; long-stream semantics are
/// not this layer's business, and this check judges only the closed set and the bounds.
fn validate_stream_request_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 10] = [
        "schema",
        "method",
        "route",
        "path",
        "query",
        "headers",
        "body_b64",
        "assertion",
        "entry_device",
        "request_id",
    ];
    if !(object.len() == FIELDS.len() || object.len() == FIELDS.len() + 1)
        || FIELDS.iter().any(|field| !object.contains_key(*field))
        || (object.len() == FIELDS.len() + 1 && !object.contains_key("cursor"))
    {
        return Err(EntryCallError::Malformed);
    }
    if let Some(cursor) = object.get("cursor") {
        if cursor.as_u64().is_none() {
            return Err(EntryCallError::Malformed);
        }
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.request.v1" {
        return Err(EntryCallError::Malformed);
    }
    let method = string("method")?;
    if method.is_empty()
        || method.chars().count() > 16
        || !method
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(EntryCallError::Malformed);
    }
    if string("route")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    let path = string("path")?;
    if path.is_empty() || !path.starts_with('/') || path.len() > 2048 {
        return Err(EntryCallError::Malformed);
    }
    match object.get("query") {
        Some(Value::Null) => {}
        Some(Value::String(query)) if query.len() <= 8192 => {}
        _ => return Err(EntryCallError::Malformed),
    }
    match object.get("body_b64") {
        Some(Value::Null) | Some(Value::String(_)) => {}
        _ => return Err(EntryCallError::Malformed),
    }
    let headers = object
        .get("headers")
        .and_then(Value::as_object)
        .ok_or(EntryCallError::Malformed)?;
    if headers.len() > 32
        || headers.iter().any(|(name, value)| {
            name.is_empty()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
                || !value.is_string()
        })
        || serde_json::to_vec(headers).map_or(true, |text| text.len() > 8192)
    {
        return Err(EntryCallError::Malformed);
    }
    if string("assertion")?.is_empty() {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("entry_device")?, 64) {
        return Err(EntryCallError::Malformed);
    }
    if !is_lower_hex(string("request_id")?, 32) {
        return Err(EntryCallError::Malformed);
    }
    Ok(())
}

/// The closed inner shape of one [`ENTRY_OP_ROUTE_GRANT`] body: exactly five fields.
///
/// ```text
/// { "schema": "entry.route.v1", "service": <ServiceName>, "target": <64 hex> | null,
///   "assertion": <AssertionEnvelope>, "proof": <ProofEnvelope> }
/// ```
///
/// This is an *ask*, not a grant: the entry names the service it was asked for, the target when
/// the door already named one (`null` leaves resolution to the console, the `mcp.proxy` case),
/// and the caller's credential split into its two envelopes so the console can verify the holder
/// itself before it issues anything. Caller, workspace, epoch, the one-shot route id and the
/// candidates never travel in the body - they are the issuing door's verified facts, exactly as
/// `GrantInput` documents them on the console side. Signatures inside the envelopes are carried,
/// not checked: this crate is crypto-free, and verification is the issuer's pass.
///
/// A named target binds the proof: `proof.proof.target` must be `mcp:<target>`, the door
/// spelling the browser entry already verifies against. With no named target there is nothing
/// in the body to bind against, so only the proof's own shape is checked here and the binding is
/// the issuer's job once it has resolved the target. Every inner refusal collapses to
/// [`EntryCallError::Malformed`], the same closed answer the http inner shape gives.
fn validate_route_grant_body(
    object: &serde_json::Map<String, Value>,
) -> Result<(), EntryCallError> {
    const FIELDS: [&str; 5] = ["schema", "service", "target", "assertion", "proof"];
    if object.len() != FIELDS.len() || FIELDS.iter().any(|field| !object.contains_key(*field)) {
        return Err(EntryCallError::Malformed);
    }
    let string = |name: &str| -> Result<&str, EntryCallError> {
        object
            .get(name)
            .and_then(Value::as_str)
            .ok_or(EntryCallError::Malformed)
    };
    if string("schema")? != "entry.route.v1" {
        return Err(EntryCallError::Malformed);
    }
    if ServiceName::parse(string("service")?).is_err() {
        return Err(EntryCallError::Malformed);
    }
    let target = match object.get("target") {
        Some(Value::Null) => None,
        Some(Value::String(text)) if is_lower_hex(text, 64) => Some(text.as_str()),
        _ => return Err(EntryCallError::Malformed),
    };
    AssertionEnvelope::from_value(object.get("assertion").expect("closed set"))
        .map_err(|_| EntryCallError::Malformed)?;
    let proof = ProofEnvelope::from_value(object.get("proof").expect("closed set"))
        .map_err(|_| EntryCallError::Malformed)?;
    if let Some(target) = target {
        if proof.proof.target != format!("mcp:{target}") {
            return Err(EntryCallError::Malformed);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::entry_tests::{valid_http_body, valid_route_body};

    fn valid_stream_body() -> Value {
        valid_http_body()
    }

    #[test]
    fn an_entry_call_refuses_an_unknown_version_op_or_oversized_body() {
        let good = EntryCall::new(ENTRY_OP_REFRESH, json!({"refresh": "00".repeat(32)}));
        assert_eq!(good.validate(), Ok(()));

        let mut wrong_version = good.clone();
        wrong_version.v = 2;
        assert_eq!(
            wrong_version.validate(),
            Err(EntryCallError::UnsupportedVersion)
        );

        let mut unknown = good.clone();
        unknown.op = "auth.logout".to_owned();
        assert_eq!(unknown.validate(), Err(EntryCallError::UnknownOp));

        let oversized = EntryCall::new(
            ENTRY_OP_REFRESH,
            json!({"x": "a".repeat(MAX_ENTRY_BODY_BYTES)}),
        );
        assert_eq!(oversized.validate(), Err(EntryCallError::Malformed));

        let not_an_object = EntryCall::new(ENTRY_OP_REFRESH, json!(["x"]));
        assert_eq!(not_an_object.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn an_http_entry_body_over_8mib_is_malformed_but_bootstrap_keeps_64kib() {
        let mut over_body = valid_http_body();
        over_body["body_b64"] = json!("a".repeat(MAX_ENTRY_HTTP_BODY_BYTES));
        let over = EntryCall::new(ENTRY_OP_HTTP_REQUEST, over_body);
        assert_eq!(over.validate(), Err(EntryCallError::Malformed));

        let mut middle_body = valid_http_body();
        middle_body["body_b64"] = json!("a".repeat(128 * 1024));
        let middle_http = EntryCall::new(ENTRY_OP_HTTP_REQUEST, middle_body.clone());
        assert_eq!(middle_http.validate(), Ok(()));

        let middle_bootstrap = EntryCall::new(ENTRY_OP_REFRESH, middle_body);
        assert_eq!(middle_bootstrap.validate(), Err(EntryCallError::Malformed));
    }

    #[test]
    fn an_entry_http_inner_body_must_name_its_schema_route_and_request_id() {
        let valid = valid_http_body();
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_HTTP_REQUEST, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        let mut missing_schema = valid.clone();
        missing_schema
            .as_object_mut()
            .expect("body is object")
            .remove("schema");
        refused(missing_schema);

        let mut wrong_schema = valid.clone();
        wrong_schema["schema"] = json!("entry.request.v999");
        refused(wrong_schema);

        let mut missing_route = valid.clone();
        missing_route
            .as_object_mut()
            .expect("body is object")
            .remove("route");
        refused(missing_route);

        let mut uppercase_request_id = valid.clone();
        uppercase_request_id["request_id"] = json!("0123456789ABCDEF0123456789ABCDEF");
        refused(uppercase_request_id);

        let mut short_request_id = valid.clone();
        short_request_id["request_id"] = json!("0".repeat(31));
        refused(short_request_id);

        let mut long_path = valid.clone();
        long_path["path"] = json!(format!("/{}", "a".repeat(2048)));
        refused(long_path);

        let mut many_headers = valid.clone();
        let mut headers = serde_json::Map::new();
        for i in 0..33 {
            headers.insert(format!("x-{i}"), json!("v"));
        }
        many_headers["headers"] = Value::Object(headers);
        refused(many_headers);

        let mut extra_field = valid;
        extra_field["surprise"] = json!(true);
        refused(extra_field);
    }

    #[test]
    fn an_entry_route_inner_body_is_a_closed_five_field_set_with_proof() {
        let valid = valid_route_body();
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_ROUTE_GRANT, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        for field in ["schema", "service", "target", "assertion", "proof"] {
            let mut missing = valid.clone();
            missing
                .as_object_mut()
                .expect("body is object")
                .remove(field);
            refused(missing);
        }

        let mut wrong_schema = valid.clone();
        wrong_schema["schema"] = json!("entry.route.v999");
        refused(wrong_schema);

        let mut uppercase_service = valid.clone();
        uppercase_service["service"] = json!("Terminal.Create");
        refused(uppercase_service);

        let mut uppercase_target = valid.clone();
        uppercase_target["target"] =
            json!("0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF");
        refused(uppercase_target);

        let mut short_target = valid.clone();
        short_target["target"] = json!("0".repeat(63));
        refused(short_target);

        let mut mistyped_target = valid.clone();
        mistyped_target["target"] = json!(7);
        refused(mistyped_target);

        // A proof bound to another target does not answer a named-target request.
        let mut other_target_proof = valid.clone();
        other_target_proof["proof"]["proof"]["target"] = json!(format!("mcp:{}", "e".repeat(64)));
        refused(other_target_proof);

        let mut bad_proof_signature = valid.clone();
        bad_proof_signature["proof"]["signature"] = json!("zz");
        refused(bad_proof_signature);

        let mut bad_assertion_signature = valid.clone();
        bad_assertion_signature["assertion"]["signature"] = json!("zz");
        refused(bad_assertion_signature);

        let mut extra_field = valid;
        extra_field["surprise"] = json!(true);
        refused(extra_field);
    }

    #[test]
    fn an_entry_route_body_over_the_bootstrap_cap_is_malformed_but_http_keeps_8mib() {
        let mut over_body = valid_route_body();
        over_body["service"] = json!("a".repeat(MAX_ENTRY_BODY_BYTES));
        let over = EntryCall::new(ENTRY_OP_ROUTE_GRANT, over_body);
        assert_eq!(over.validate(), Err(EntryCallError::Malformed));

        let mut middle_body = valid_http_body();
        middle_body["body_b64"] = json!("a".repeat(128 * 1024));
        let middle_http = EntryCall::new(ENTRY_OP_HTTP_REQUEST, middle_body);
        assert_eq!(middle_http.validate(), Ok(()));
    }

    #[test]
    fn an_entry_route_body_may_leave_the_target_to_console_resolution() {
        let mut unresolved = valid_route_body();
        unresolved["target"] = Value::Null;
        let call = EntryCall::new(ENTRY_OP_ROUTE_GRANT, unresolved);
        assert_eq!(call.validate(), Ok(()));
    }

    #[test]
    fn a_stream_call_with_the_full_closed_shape_validates() {
        let plain = EntryCall::new(ENTRY_OP_STREAM_REQUEST, valid_stream_body());
        assert_eq!(plain.validate(), Ok(()));

        let mut with_cursor = valid_stream_body();
        with_cursor["cursor"] = json!(0);
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, with_cursor);
        assert_eq!(call.validate(), Ok(()));

        let mut later_cursor = valid_stream_body();
        later_cursor["cursor"] = json!(12345);
        let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, later_cursor);
        assert_eq!(call.validate(), Ok(()));
    }

    #[test]
    fn a_stream_call_refuses_missing_unknown_or_bad_cursor_fields() {
        let refused = |body: Value| {
            let call = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body);
            assert_eq!(call.validate(), Err(EntryCallError::Malformed));
        };

        let mut missing_route = valid_stream_body();
        missing_route
            .as_object_mut()
            .expect("body is object")
            .remove("route");
        refused(missing_route);

        let mut extra_field = valid_stream_body();
        extra_field["surprise"] = json!(true);
        refused(extra_field);

        let mut extra_with_cursor = valid_stream_body();
        extra_with_cursor["cursor"] = json!(0);
        extra_with_cursor["surprise"] = json!(true);
        refused(extra_with_cursor);

        let mut string_cursor = valid_stream_body();
        string_cursor["cursor"] = json!("0");
        refused(string_cursor);

        let mut negative_cursor = valid_stream_body();
        negative_cursor["cursor"] = json!(-1);
        refused(negative_cursor);

        let mut float_cursor = valid_stream_body();
        float_cursor["cursor"] = json!(1.5);
        refused(float_cursor);

        let mut null_cursor = valid_stream_body();
        null_cursor["cursor"] = Value::Null;
        refused(null_cursor);

        let mut wrong_schema = valid_stream_body();
        wrong_schema["schema"] = json!("entry.request.v999");
        refused(wrong_schema);
    }

    #[test]
    fn a_stream_call_at_the_body_cap_validates_and_one_over_refuses() {
        let mut body = valid_stream_body();
        body["body_b64"] = json!("");
        let base = serde_json::to_vec(&body)
            .expect("the body serializes")
            .len();
        let pad = MAX_ENTRY_STREAM_BODY_BYTES - base;
        body["body_b64"] = json!("a".repeat(pad));
        assert_eq!(
            serde_json::to_vec(&body)
                .expect("the body serializes")
                .len(),
            MAX_ENTRY_STREAM_BODY_BYTES
        );
        let at_cap = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body.clone());
        assert_eq!(at_cap.validate(), Ok(()));

        body["body_b64"] = json!("a".repeat(pad + 1));
        let over_cap = EntryCall::new(ENTRY_OP_STREAM_REQUEST, body);
        assert_eq!(over_cap.validate(), Err(EntryCallError::Malformed));
    }
}

/// The control plane's answer to one [`EntryCall`], correlated by the frame id.
///
/// On the wire it rides a frame of its own: `{"id": N, "entry_reply": {"v": 1, "ok": true, ...}}`.
/// A refusal carries a closed code in `body.error` and never the assertion, a credential or a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryReply {
    /// The schema version; the same one the call carried.
    pub v: u8,
    /// Whether the operation succeeded.
    pub ok: bool,
    /// The operation's answer, or `{"error": <closed code>}`.
    pub body: Value,
}

impl EntryReply {
    /// A successful answer.
    pub fn ok(body: Value) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            ok: true,
            body,
        }
    }

    /// A refusal that names one closed code.
    pub fn refused(code: &str) -> Self {
        Self {
            v: ENTRY_CALL_VERSION,
            ok: false,
            body: serde_json::json!({ "error": code }),
        }
    }
}
