//! Fleet-token default scope and the read-only scope diagnostics shown on the Access page.
//!
//! A fleet token stores the tool allowlist that was current when it was minted. The default
//! scope is every registered tool except the internal/operator-only tools
//! (`operator::access::AI_INTERNAL_TOOLS`, currently 8 tools: `txn.*`, `browser.cast`,
//! `plugins.add`/`remove`/`restart` and `records.manage`, leaving 68 of the 76-tool registry). A
//! later release can add
//! tools, so an old token can be missing new tools or carry internal extras (for example a token
//! minted before the 2026-12-27 plugin hardening carries `plugins.add`/`remove`/`restart`); the
//! token still works as signed, its stored tools are never rewritten, and the page reports the
//! difference so an operator can re-mint it deliberately.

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

#[cfg(test)]
mod tests {
    use super::*;

    fn token(id: &str, tools: Vec<String>) -> TokenRecord {
        TokenRecord {
            id: id.to_owned(),
            name: "agent".to_owned(),
            token_hash: "ab".repeat(32),
            device_ids: vec!["cd".repeat(32)],
            tools,
            allow_destructive: true,
            expires_at_ms: None,
            issuer: "admin".to_owned(),
            epoch: 1,
        }
    }

    fn all_registry_tools() -> Vec<String> {
        summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools.iter())
            .map(|tool| tool.name.to_owned())
            .collect()
    }

    #[test]
    fn default_fleet_scope_is_the_68_tool_ai_surface_without_the_eight_internal_tools() {
        let defaults = default_fleet_tools();
        let registry = all_registry_tools();
        assert_eq!(registry.len(), 76, "the built-in registry count");
        assert_eq!(
            defaults.len(),
            68,
            "the default fleet scope is 76 registry tools minus 8 internal/operator-only tools"
        );
        for internal in crate::operator::access::AI_INTERNAL_TOOLS {
            assert!(
                !defaults.iter().any(|tool| tool == internal),
                "{internal} must not enter a new default fleet scope"
            );
        }
        for kept in [
            "task.begin",
            "browser.click",
            "plugins.list",
            "plugins.inspect",
            "plugins.logs",
        ] {
            assert!(
                defaults.iter().any(|tool| tool == kept),
                "{kept} stays in the default fleet scope"
            );
        }
    }

    #[test]
    fn a_token_minted_before_the_plugin_hardening_stays_readable_and_is_scope_stale() {
        // The old default scope: every registry tool except `txn.*` and `browser.cast`, which
        // included the three plugin mutations now reserved for the operator page.
        let old_scope: Vec<String> = all_registry_tools()
            .into_iter()
            .filter(|name| !name.starts_with("txn.") && name != "browser.cast")
            .collect();
        assert_eq!(old_scope.len(), 72, "the pre-hardening default scope");
        assert!(old_scope.iter().any(|name| name == "plugins.add"));

        let defaults = default_fleet_tools();
        let rows = token_rows(&[token("old", old_scope.clone())], &[], &defaults);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        // The stored scope is reported as signed (no format migration / silent rewrite).
        assert_eq!(row["tools"].as_array().map(Vec::len), Some(72), "{row}");
        assert!(row["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "plugins.add"));
        assert_eq!(row["tool_count"], 72, "{row}");
        assert_eq!(row["default_tool_count"], 68, "{row}");
        assert_eq!(row["missing_tools"], serde_json::json!([]), "{row}");
        let extras: Vec<&str> = row["extra_tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool.as_str().unwrap())
            .collect();
        assert_eq!(
            extras,
            vec![
                "records.manage",
                "plugins.add",
                "plugins.remove",
                "plugins.restart"
            ],
            "the three plugin mutations and records.manage are diagnosed as extras: {row}"
        );
        assert_eq!(row["scope_stale"], true, "{row}");

        // A token minted with the current default is neither missing nor extra.
        let rows = token_rows(&[token("fresh", defaults.clone())], &[], &defaults);
        let row = &rows[0];
        assert_eq!(row["tool_count"], 68, "{row}");
        assert_eq!(row["default_tool_count"], 68, "{row}");
        assert_eq!(row["extra_tools"], serde_json::json!([]), "{row}");
        assert_eq!(row["missing_tools"], serde_json::json!([]), "{row}");
        assert_eq!(row["scope_stale"], false, "{row}");
    }
}
