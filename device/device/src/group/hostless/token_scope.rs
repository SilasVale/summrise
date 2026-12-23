//! Fleet-token default scope and the read-only scope diagnostics shown on the Access page.
//!
//! A fleet token stores the tool allowlist that was current when it was minted. The default
//! scope is every registered tool except the four internal page/control-plane tools
//! (`operator::access::AI_INTERNAL_TOOLS`, currently 60 tools). A later release can add tools,
//! so an old token can be missing new tools or carry internal extras; the token still works as
//! signed, and the page reports the difference so an operator can re-mint it deliberately.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::group::fence::TokenRecord;

/// The current default fleet-token tool scope: every registered tool except the internal tools
/// that AI doors never advertise. Sorted and deduplicated.
pub(crate) fn default_fleet_tools() -> Vec<String> {
    let mut tools: Vec<String> = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools.iter())
        .map(|tool| tool.name.to_owned())
        .filter(|tool| {
            !crate::operator::access::AI_INTERNAL_TOOLS
                .iter()
                .any(|internal| internal == tool)
        })
        .collect();
    tools.sort();
    tools.dedup();
    tools
}

/// Build the `GET /api/group/tokens` rows (active tokens with scope diagnostics, then revoked
/// tombstones). Token secrets never enter this read.
pub(crate) fn token_rows(
    tokens: &[TokenRecord],
    revocations: &[crate::group::fence::TokenRevocation],
    default_tools: &[String],
) -> Vec<Value> {
    let default_set: BTreeSet<&str> = default_tools.iter().map(String::as_str).collect();
    let mut rows: Vec<Value> = Vec::new();
    for token in tokens {
        let token_set: BTreeSet<&str> = token.tools.iter().map(String::as_str).collect();
        let missing_tools: Vec<&String> = default_tools
            .iter()
            .filter(|tool| !token_set.contains(tool.as_str()))
            .collect();
        let extra_tools: Vec<&String> = token
            .tools
            .iter()
            .filter(|tool| !default_set.contains(tool.as_str()))
            .collect();
        let scope_stale = !missing_tools.is_empty() || !extra_tools.is_empty();
        rows.push(json!({
            "id": token.id,
            "name": token.name,
            "kind": "fleet",
            "device_ids": token.device_ids,
            "tools": token.tools,
            "tool_count": token.tools.len(),
            "default_tool_count": default_tools.len(),
            "missing_tools": missing_tools,
            "extra_tools": extra_tools,
            "scope_stale": scope_stale,
            "allow_destructive": token.allow_destructive,
            "created_ms": 0,
            "expires_ms": token.expires_at_ms,
            "issuer": token.issuer,
            "epoch": token.epoch,
            "revoked": false,
            "revoked_ms": null,
            "last_used": null,
            "last_used_note": "not tracked; see Activity",
        }));
    }
    for revocation in revocations {
        rows.push(json!({
            "id": revocation.token_id,
            "name": null,
            "kind": "fleet",
            "device_ids": [],
            "tools": [],
            "tool_count": 0,
            "default_tool_count": default_tools.len(),
            "missing_tools": [],
            "extra_tools": [],
            "scope_stale": false,
            "allow_destructive": false,
            "created_ms": 0,
            "expires_ms": null,
            "issuer": null,
            "epoch": null,
            "revoked": true,
            "revoked_ms": null,
            "last_used": null,
            "last_used_note": "not tracked; see Activity",
        }));
    }
    rows
}
