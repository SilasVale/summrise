//! The broker supervisor's session and target bookkeeping, and its tool mapping.
//!
//! Split out of `capabilities::browser::broker::supervisor` as a pure move.

use super::super::tools::refused;
use super::client::*;
use super::supervisor::*;
use super::*;
use crate::mcp::{parse, ToolError};
use serde_json::Map;

impl BrokerSupervisor {
    pub(in crate::capabilities::browser) fn owner_key(session: Option<&str>) -> String {
        session.unwrap_or("machine").to_owned()
    }

    /// Best-effort "session ended" cleanup. A fresh MCP session id means the previous one is gone;
    /// its broker contexts are closed before the new one is opened. `machine` (no transaction) is
    /// deliberately kept: unrelated calls without a session must not reap each other's pages.
    pub(in crate::capabilities::browser) async fn prune_owners(&self, keep: &str) {
        let stale: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .keys()
            .filter(|owner| owner.as_str() != keep && owner.as_str() != "machine")
            .cloned()
            .collect();
        for owner in stale {
            self.close_owner(&owner).await;
        }
    }

    /// Close every broker context an MCP session owns.
    ///
    /// This is the session-end hook. The MCP service calls it from `txn.commit`/`txn.abort`, the
    /// idle-transaction reaper and terminal-session close, so cleanup does not wait for a later
    /// `browser.*` call (which, with the four-context cap, could be refused). `browser.shutdown`
    /// and the stale-owner prune above remain additional callers.
    pub async fn close_session(&self, session: &str) {
        self.close_owner(session).await;
    }

    pub(in crate::capabilities::browser) async fn close_owner(&self, owner: &str) {
        let targets: Vec<String> = self
            .sessions
            .lock()
            .expect("the broker session map")
            .remove(owner)
            .unwrap_or_default();
        for target in targets {
            // Send the close while the capability is still on file: `/session/:sid/close` is gated
            // by the capability minted at open, so forgetting it first would turn cleanup into a
            // 404 and leak the broker context. Forget it only after the request is on the wire.
            let _ = self
                .request(
                    reqwest::Method::POST,
                    &format!("/session/{target}/close"),
                    Some(json!({})),
                    false,
                )
                .await;
            self.targets
                .lock()
                .expect("the broker target map")
                .remove(&target);
            self.capabilities
                .lock()
                .expect("the broker capability map")
                .remove(&target);
        }
    }

    pub(in crate::capabilities::browser) fn remember(
        &self,
        owner: &str,
        target: &str,
        url: &str,
        title: &str,
    ) {
        self.sessions
            .lock()
            .expect("the broker session map")
            .entry(owner.to_owned())
            .or_default()
            .push(target.to_owned());
        self.targets.lock().expect("the broker target map").insert(
            target.to_owned(),
            BrokerTarget {
                title: title.to_owned(),
                url: url.to_owned(),
            },
        );
    }

    pub(in crate::capabilities::browser) fn knows(&self, target: &str) -> bool {
        self.targets
            .lock()
            .expect("the broker target map")
            .contains_key(target)
    }

    /// Map one `browser.*` tool onto the §2 endpoints, preserving every response shape the legacy
    /// path produced. `browser.cast` is intentionally absent (the broker has no cast endpoint); the
    /// caller refuses it in `on` mode rather than starting a second, legacy Chrome.
    pub(in crate::capabilities::browser) async fn call_tool(
        &self,
        session: Option<&str>,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<String, ToolError> {
        let owner = Self::owner_key(session);
        let invalid_target = || {
            ToolError::Refused(format!(
                "{tool}: the target is not an open page in this browser; use browser.list"
            ))
        };
        match tool {
            "browser.list" => {
                // GET /health is the only broker-side page observable in §2. It both proves reachability
                // and supplies the count; the rows themselves are the sessions this adapter opened.
                self.refresh_health()
                    .await
                    .map_err(|error| refused(tool, error))?;
                // The adapter's target map is a HashMap: pin the row order by target id so callers
                // can compare `browser.list` arrays across processes and restarts.
                let mut targets: Vec<(String, BrokerTarget)> = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .iter()
                    .map(|(id, target)| (id.clone(), target.clone()))
                    .collect();
                targets.sort_by(|a, b| a.0.cmp(&b.0));
                let rows: Vec<Value> = targets
                    .iter()
                    .map(|(id, target)| {
                        json!({
                            "id": id,
                            "title": target.title,
                            "url": target.url,
                            "type": "page",
                        })
                    })
                    .collect();
                Ok(Value::Array(rows).to_string())
            }
            "browser.open" => {
                let arguments: BrowserOpenArgs = parse(arguments, tool)?;
                self.prune_owners(&owner).await;
                let count: usize = self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values()
                    .map(Vec::len)
                    .sum();
                if count >= MAX_BROKER_CONTEXTS {
                    return Err(ToolError::Refused(format!(
                        "{tool}: at most {MAX_BROKER_CONTEXTS} browser sessions may be open"
                    )));
                }
                let opened = self
                    .request(
                        reqwest::Method::POST,
                        "/session/open",
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let target = opened
                    .get("session")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted session"))
                    })?;
                let capability = opened
                    .get("capability")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted capability"))
                    })?;
                self.remember(&owner, target, &arguments.url, "");
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .insert(target.to_owned(), capability.to_owned());
                Ok(json!({ "target": target, "url": arguments.url }).to_string())
            }
            "browser.navigate" => {
                let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/navigate", arguments.target),
                        Some(json!({ "url": arguments.url })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let title = result
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Some(entry) = self
                    .targets
                    .lock()
                    .expect("the broker target map")
                    .get_mut(&arguments.target)
                {
                    entry.url = arguments.url.clone();
                    entry.title = title;
                }
                Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
            }
            "browser.eval" => {
                let arguments: BrowserEvalArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/eval", arguments.target),
                        Some(json!({ "expr": arguments.expression })),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let mut value = json!({ "type": result.get("kind").and_then(Value::as_str).unwrap_or("undefined") });
                // A present `value` is forwarded unchanged, including JSON null: the legacy path
                // inserts `"value": null` for `Some(Null)`, and `on` must answer the same shape.
                if let Some(result) = result.get("value") {
                    value["value"] = result.clone();
                }
                Ok(value.to_string())
            }
            "browser.screenshot" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/screenshot", arguments.target),
                        Some(json!({})),
                        true,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                let data = result
                    .get("png_b64")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        ToolError::Internal(format!("{tool}: broker omitted png_b64"))
                    })?;
                Ok(json!({
                    "format": "png",
                    "data": data,
                    "bytes": decoded_base64_len(data),
                })
                .to_string())
            }
            "browser.close" => {
                let arguments: BrowserTargetArgs = parse(arguments, tool)?;
                if !self.knows(&arguments.target) {
                    return Err(invalid_target());
                }
                let result = self
                    .request(
                        reqwest::Method::POST,
                        &format!("/session/{}/close", arguments.target),
                        Some(json!({})),
                        false,
                    )
                    .await
                    .map_err(|error| refused(tool, error))?;
                self.targets
                    .lock()
                    .expect("the broker target map")
                    .remove(&arguments.target);
                self.capabilities
                    .lock()
                    .expect("the broker capability map")
                    .remove(&arguments.target);
                for targets in self
                    .sessions
                    .lock()
                    .expect("the broker session map")
                    .values_mut()
                {
                    targets.retain(|target| target != &arguments.target);
                }
                let closed = result
                    .get("closed")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                Ok(json!({ "closed": closed }).to_string())
            }
            "browser.shutdown" => {
                // The shutdown verb ends every MCP session this device knows, including the one
                // that called it; closing them first is the explicit "session ended" mapping.
                self.close_session(&owner).await;
                self.shutdown().await;
                Ok(json!({ "stopped": true }).to_string())
            }
            other => Err(ToolError::Internal(format!(
                "{other}: the browser capability does not declare this tool"
            ))),
        }
    }
}
