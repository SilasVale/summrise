//! Gateway-captured AI client attribution: the optional `X-Summrise-Client-*` headers.
//!
//! The headers are **display attribution and client-scoped task binding only, never an
//! authorization input**: the token still authenticates the call, and a malformed or absent header
//! never refuses it — it falls back to today's token-derived label and holder. The three headers
//! are bounded and sanitised with the same `ClientAttribution` rules as `initialize.clientInfo`:
//!
//! * `X-Summrise-Client-Id` — a stable id, `[A-Za-z0-9._-]{1,64}`; used for the audit row's
//!   `client_id` and to scope the task-resolution holder of a fleet-token call so two concurrent
//!   clients sharing one token do not share tasks;
//! * `X-Summrise-Client-Name` / `X-Summrise-Client-Version` — display name and optional version.
//!
//! On the fleet doors the gateway parses the headers and stamps the sanitised hint into a reserved
//! JSON-RPC member of the forwarded request ([`GATEWAY_CLIENT_FIELD`]); it removes any
//! client-supplied copy before stamping, so a raw client can never label itself. The target reads
//! that stamped member for display attribution, while a raw `_meta.summrise.client` claim stays
//! ignored (F5).

use axum::http::HeaderMap;
use serde_json::{Map, Value};
use summrise_core::{ClientAttribution, Holder, HolderKind};

/// The stable client-id header accepted on AI doors (optional in this additive lane).
pub(crate) const CLIENT_ID_HEADER: &str = "x-summrise-client-id";
/// The client display-name header.
pub(crate) const CLIENT_NAME_HEADER: &str = "x-summrise-client-name";
/// The client display-version header.
pub(crate) const CLIENT_VERSION_HEADER: &str = "x-summrise-client-version";

/// The reserved JSON-RPC member a gateway stamps with the captured client hint. It is never part
/// of the MCP protocol: a gateway strips any client-supplied copy and writes its own, and the
/// target only reads it as display attribution / task-holder scoping (never authorization).
///
/// For a `tools/call` the gateway always writes the member, even when no header was accepted, and
/// marks it `"contract": true`: that marker is the target's proof the call arrived through an AI
/// door, so the hard contract (`client_identity_required`, `task_required`) is enforced there and
/// on no legacy/raw/page path. `initialize` and `tools/list` stay unmarked and open.
pub(crate) const GATEWAY_CLIENT_FIELD: &str = "_summrise_gateway_client";

/// The marker member's key saying the gateway stamped this `tools/call` for the hard AI contract.
pub(crate) const CONTRACT_FIELD: &str = "contract";

/// Whether `id` has the bounded stable client-id shape `[A-Za-z0-9._-]{1,64}`.
pub(crate) fn valid_client_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// The optional client attribution one AI door captured from its HTTP headers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClientHint {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) version: Option<String>,
    /// The gateway stamped this request for the hard AI contract (always true on a stamped
    /// `tools/call`, even when no header was accepted); never read from a plain header parse.
    pub(crate) contract: bool,
}

impl ClientHint {
    /// Parse the `X-Summrise-Client-*` headers. Never fails: an absent, malformed, non-UTF-8 or
    /// duplicated value is ignored (the caller falls back to today's attribution).
    pub(crate) fn from_headers(headers: &HeaderMap) -> ClientHint {
        let single = |name: &str| -> Option<String> {
            let mut values = headers.get_all(name).iter();
            let first = values.next()?;
            if values.next().is_some() {
                return None;
            }
            first.to_str().ok().map(|value| value.trim().to_owned())
        };
        let id = single(CLIENT_ID_HEADER).filter(|id| valid_client_id(id));
        let raw_name = single(CLIENT_NAME_HEADER);
        let raw_version = single(CLIENT_VERSION_HEADER);
        let (name, version) = sanitized_parts(raw_name.as_deref(), raw_version.as_deref());
        ClientHint {
            id,
            name,
            version,
            contract: false,
        }
    }

    /// Whether the hint names nothing at all and carries no contract marker.
    pub(crate) fn is_empty(&self) -> bool {
        !self.contract && self.id.is_none() && self.name.is_none() && self.version.is_none()
    }

    /// Whether the gateway stamped this request as a hard-contract `tools/call`.
    pub(crate) fn is_contract(&self) -> bool {
        self.contract
    }

    /// Validate one stamped JSON object back into a hint (the target never trusts raw shapes).
    pub(crate) fn from_value(value: &Value) -> ClientHint {
        let Some(object) = value.as_object() else {
            return ClientHint::default();
        };
        let id = object
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| valid_client_id(id))
            .map(str::to_owned);
        let raw_name = object.get("name").and_then(Value::as_str);
        let raw_version = object.get("version").and_then(Value::as_str);
        let (name, version) = sanitized_parts(raw_name, raw_version);
        let contract = object
            .get(CONTRACT_FIELD)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        ClientHint {
            id,
            name,
            version,
            contract,
        }
    }

    /// The JSON object a gateway stamps: only the accepted fields, bounded and sanitised.
    pub(crate) fn to_value(&self) -> Value {
        let mut object = Map::new();
        if self.contract {
            object.insert(CONTRACT_FIELD.to_owned(), Value::Bool(true));
        }
        if let Some(id) = &self.id {
            object.insert("id".to_owned(), Value::String(id.clone()));
        }
        if let Some(name) = &self.name {
            object.insert("name".to_owned(), Value::String(name.clone()));
        }
        if let Some(version) = &self.version {
            object.insert("version".to_owned(), Value::String(version.clone()));
        }
        Value::Object(object)
    }

    /// Remove any client-supplied copy and stamp this hint into the forwarded request.
    ///
    /// A `tools/call` always gets the member with `"contract": true`, even when no header was
    /// accepted: the marker is how the target knows the call came through an AI door and the hard
    /// contract applies. `initialize`, `tools/list` and other methods get no member (they stay
    /// open). A gateway always calls this, so a client can never supply its own copy.
    pub(crate) fn stamp(&self, request: &mut Value) {
        let Some(object) = request.as_object_mut() else {
            return;
        };
        object.remove(GATEWAY_CLIENT_FIELD);
        let tools_call = object.get("method").and_then(Value::as_str) == Some("tools/call");
        if !tools_call {
            return;
        }
        let mut stamped = self.clone();
        stamped.contract = true;
        object.insert(GATEWAY_CLIENT_FIELD.to_owned(), stamped.to_value());
    }

    /// Remove any client-supplied gateway member (a gateway does this before stamping its own,
    /// and it also keeps a raw request from carrying one through a stripped path).
    pub(crate) fn strip(request: &mut Value) {
        if let Some(object) = request.as_object_mut() {
            object.remove(GATEWAY_CLIENT_FIELD);
        }
    }

    /// The gateway-stamped attribution on a forwarded request, when present. A stamped
    /// `tools/call` without headers is still present because it carries the contract marker.
    pub(crate) fn from_request(request: &Value) -> Option<ClientHint> {
        let hint = ClientHint::from_value(request.get(GATEWAY_CLIENT_FIELD)?);
        (!hint.is_empty()).then_some(hint)
    }

    /// The sanitized `{name, version}` attribution to carry in a task or call context, when a
    /// usable display name was sent.
    pub(crate) fn attribution(&self) -> Option<ClientAttribution> {
        self.name
            .as_deref()
            .and_then(|name| ClientAttribution::sanitized(name, self.version.as_deref()))
    }
}

/// Split sanitised `(name, version)` with the `ClientAttribution` bounds. A version without a
/// usable name is dropped with the name: `ClientAttribution` carries them as one pair.
fn sanitized_parts(name: Option<&str>, version: Option<&str>) -> (Option<String>, Option<String>) {
    match name.and_then(|name| ClientAttribution::sanitized(name, version)) {
        Some(client) => (Some(client.name), client.version),
        None => (None, None),
    }
}

/// The task-resolution holder identity for one call with an optional stable client id.
///
/// Only a hostless fleet-token holder is client-scoped: `token:<record>:<caller>` becomes
/// `token:<record>:<caller>#<client_id>`, so two concurrent clients sharing one token get separate
/// current-task bindings and task ownership while the token record id, caller parsing and the
/// whole token schema stay unchanged. Every other holder — and every call without a client id —
/// keeps today's holder exactly.
pub(crate) fn scoped_holder(holder: &Holder, client_id: Option<&str>) -> Holder {
    let Some(client_id) = client_id.filter(|id| valid_client_id(id)) else {
        return holder.clone();
    };
    let fleet = holder.kind == HolderKind::Token && holder.caller_device_id().is_some();
    if !fleet {
        return holder.clone();
    }
    let Some(base) = holder.token_id.as_deref() else {
        return holder.clone();
    };
    Holder {
        kind: holder.kind,
        token_id: Some(format!("{base}#{client_id}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn valid_headers_parse_and_malformed_values_are_ignored() {
        let hint = ClientHint::from_headers(&headers(&[
            (CLIENT_ID_HEADER, "dsh-local_1.0"),
            (CLIENT_NAME_HEADER, "  DeepSeek\tHarness  "),
            (CLIENT_VERSION_HEADER, " 0.4.0 "),
        ]));
        assert_eq!(hint.id.as_deref(), Some("dsh-local_1.0"));
        assert_eq!(hint.name.as_deref(), Some("DeepSeekHarness"));
        assert_eq!(hint.version.as_deref(), Some("0.4.0"));

        // Bad id shapes never parse; bad names fall back to absent; never an error.
        for bad in ["", "has space", "semi;colon", &"x".repeat(65)] {
            let hint = ClientHint::from_headers(&headers(&[(CLIENT_ID_HEADER, bad)]));
            assert!(hint.id.is_none(), "{bad:?}");
            assert!(hint.is_empty());
        }
        let hint = ClientHint::from_headers(&headers(&[
            (CLIENT_ID_HEADER, "ok"),
            (CLIENT_NAME_HEADER, "   "),
            (CLIENT_VERSION_HEADER, "1"),
        ]));
        assert_eq!(hint.id.as_deref(), Some("ok"));
        assert!(hint.name.is_none() && hint.version.is_none());

        // Duplicated headers are ambiguous: ignored.
        let duplicated = headers(&[(CLIENT_ID_HEADER, "a"), (CLIENT_ID_HEADER, "b")]);
        assert!(ClientHint::from_headers(&duplicated).id.is_none());
    }

    #[test]
    fn stamping_marks_every_tools_call_and_strips_a_client_supplied_member() {
        let mut request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            GATEWAY_CLIENT_FIELD: { "id": "spoof", "name": "Spoof" },
            "params": { "name": "state.get", "arguments": {} },
        });
        ClientHint {
            id: Some("dsh-local".to_owned()),
            name: Some("DeepSeek Harness".to_owned()),
            version: Some("0.4.0".to_owned()),
            contract: false,
        }
        .stamp(&mut request);
        let read = ClientHint::from_request(&request).expect("stamped hint");
        assert_eq!(read.id.as_deref(), Some("dsh-local"));
        assert_eq!(read.name.as_deref(), Some("DeepSeek Harness"));
        assert_eq!(read.version.as_deref(), Some("0.4.0"));
        assert!(
            read.is_contract(),
            "a stamped tools/call carries the contract"
        );

        // An empty hint still stamps the contract marker for tools/call: the target enforces the
        // hard contract and answers client_identity_required instead of silently falling back.
        ClientHint::default().stamp(&mut request);
        let read = ClientHint::from_request(&request).expect("contract-stamped member");
        assert!(read.is_contract());
        assert!(read.id.is_none() && read.name.is_none() && read.version.is_none());

        // initialize/tools/list stay open: no member is stamped, and a client copy is stripped.
        for method in ["initialize", "tools/list"] {
            let mut open = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": method,
                GATEWAY_CLIENT_FIELD: { "contract": true, "id": "spoof" },
                "params": {},
            });
            ClientHint {
                id: Some("dsh-local".to_owned()),
                name: Some("DeepSeek Harness".to_owned()),
                version: None,
                contract: false,
            }
            .stamp(&mut open);
            assert!(open.get(GATEWAY_CLIENT_FIELD).is_none(), "{method}: {open}");
        }
        // Plain header parsing never claims the contract marker.
        assert!(!ClientHint::from_headers(&headers(&[(CLIENT_ID_HEADER, "ok")])).is_contract());
    }

    #[test]
    fn only_fleet_token_holders_are_client_scoped() {
        let caller = "a".repeat(64);
        let fleet = Holder::direct_token("tok-1", &caller);
        let scoped = scoped_holder(&fleet, Some("client-x"));
        assert_eq!(
            scoped.identity(),
            format!("token:tok-1:{caller}#client-x"),
            "separate task identity per client id"
        );
        assert_eq!(scoped.token_record_id(), Some("tok-1"));
        assert_eq!(
            scoped.caller_device_id(),
            Some(format!("{caller}#client-x").as_str())
        );
        assert_ne!(scoped, fleet);
        assert_ne!(scoped, scoped_holder(&fleet, Some("client-y")));
        assert_eq!(
            scoped_holder(&fleet, None),
            fleet,
            "absent header keeps today's holder"
        );
        assert_eq!(
            scoped_holder(&fleet, Some("bad id")),
            fleet,
            "an invalid id never changes the holder"
        );
        // Local/install and page holders keep their legacy identity even with a client id.
        assert_eq!(
            scoped_holder(&Holder::install(), Some("client-x")),
            Holder::install()
        );
        assert_eq!(
            scoped_holder(&Holder::panel(), Some("client-x")),
            Holder::panel()
        );
        let page = Holder::page(&caller, &"b".repeat(32));
        assert_eq!(scoped_holder(&page, Some("client-x")), page);
    }
}
