//! The browser capability's tool dispatch: its declared names and their arguments.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports the
//! dispatch entry points so `capabilities::browser::{owns, names, call}` keep working.

use super::*;

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::browser`.
// ---------------------------------------------------------------------------------------------

use serde_json::Map;

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::browser::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the browser registry.
pub async fn call(
    browser: &BrowserRegistry,
    session: Option<&str>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    // `off` (the default) never reaches the broker. `shadow` only warms it and reports health,
    // so its tools still take the legacy path below. `on` maps the same names and shapes onto the
    // loopback contract; `browser.cast` is deliberately not in this set.
    if browser.broker.mode == BrowseMode::On
        && matches!(
            tool,
            "browser.list"
                | "browser.open"
                | "browser.navigate"
                | "browser.eval"
                | "browser.screenshot"
                | "browser.close"
                | "browser.shutdown"
        )
    {
        return browser.broker.call_tool(session, tool, arguments).await;
    }
    // In `on` mode the broker owns the device's one browser. Cast has no §2 endpoint, so letting it
    // fall through to the legacy CDP path would launch a second Chrome behind the broker's back and
    // break the single-writer/limit rule. Refuse it loudly instead of doing that silently.
    if browser.broker.mode == BrowseMode::On && tool == "browser.cast" {
        eprintln!(
            "summrise-device: browser.cast refused while SUMMRISE_BROWSE_BROKER=on: \
             the broker owns the only browser"
        );
        return Err(ToolError::Refused(
            "browser.cast: unavailable while the browse broker is `on`; set \
             SUMMRISE_BROWSE_BROKER=off to use the legacy CDP path"
                .to_owned(),
        ));
    }
    match tool {
        "browser.list" => {
            let targets = browser.list().await.map_err(|error| refused(tool, error))?;
            let targets: Vec<Value> = targets
                .iter()
                .map(|target| {
                    json!({
                        "id": target.id,
                        "title": target.title,
                        "url": target.url,
                        "type": target.kind,
                    })
                })
                .collect();
            Ok(Value::Array(targets).to_string())
        }
        "browser.open" => {
            let arguments: BrowserOpenArgs = parse(arguments, tool)?;
            let target = if let Some(session) = session {
                browser
                    .open_owned(&arguments.url, Some(session.to_owned()))
                    .await
            } else {
                browser.open(&arguments.url).await
            }
            .map_err(|error| refused(tool, error))?;
            Ok(json!({ "target": target, "url": arguments.url }).to_string())
        }
        "browser.navigate" => {
            let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
            browser
                .navigate(&arguments.target, &arguments.url)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
        }
        "browser.eval" => {
            let arguments: BrowserEvalArgs = parse(arguments, tool)?;
            let result = browser
                .eval(&arguments.target, &arguments.expression)
                .await
                .map_err(|error| refused(tool, error))?;
            let mut value = json!({ "type": result.kind });
            if let Some(result) = result.value {
                value["value"] = result;
            }
            Ok(value.to_string())
        }
        "browser.screenshot" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let screenshot = browser
                .screenshot(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "format": "png",
                "data": screenshot.data,
                "bytes": screenshot.bytes,
            })
            .to_string())
        }
        "browser.cast" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let frame = browser
                .cast(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({
                "format": "jpeg",
                "data": frame.data,
                "width": frame.width,
                "height": frame.height,
                "at_ms": frame.at_ms,
            })
            .to_string())
        }
        "browser.close" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            browser
                .close(&arguments.target)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "closed": true }).to_string())
        }
        "browser.shutdown" => {
            let stopped = browser.shutdown().await;
            Ok(json!({ "stopped": stopped }).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the browser capability does not declare this tool"
        ))),
    }
}

pub(super) fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `browser.open` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserOpenArgs {
    pub(super) url: String,
}

/// The arguments `browser.close`, `browser.screenshot` and `browser.cast` take.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserTargetArgs {
    pub(super) target: String,
}

/// The arguments `browser.navigate` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserNavigateArgs {
    pub(super) target: String,
    pub(super) url: String,
}

/// The arguments `browser.eval` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserEvalArgs {
    pub(super) target: String,
    pub(super) expression: String,
}
