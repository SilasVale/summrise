//! The browser capability's tool dispatch: its declared names and their arguments.
//!
//! Split out of `capabilities::browser` as a pure move; the parent re-exports the
//! dispatch entry points so `capabilities::browser::{owns, names, call}` keep working.

use super::*;

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::browser`.
// ---------------------------------------------------------------------------------------------

use serde_json::Map;

use crate::capabilities::Ctx;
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

/// Run one of this capability's tools against the browser registry in the caller's scope.
///
/// The MCP gate's scope carries the authenticated holder (O9), the resolved task and the
/// named/carried work session, so page targets are attributed and resolved for exactly the
/// caller that owns them. `browser.click`/`browser.type` are the only tools whose `target` is
/// optional; every other page tool still names one.
pub async fn call_for_ctx(
    ctx: &Ctx<'_>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    let scope = TargetScope {
        holder: Some(&ctx.holder),
        task: ctx.task,
        session: ctx.session.as_deref(),
    };
    call_scoped(ctx.browser, &scope, tool, arguments).await
}

/// The legacy session-only entry point: used by in-process tests and the broker adapter, which
/// have no authenticated holder or task. It keeps the old permissive scope (`holder: None`).
#[allow(dead_code)]
pub async fn call(
    browser: &BrowserRegistry,
    session: Option<&str>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    let scope = TargetScope {
        holder: None,
        task: None,
        session,
    };
    call_scoped(browser, &scope, tool, arguments).await
}

async fn call_scoped(
    browser: &BrowserRegistry,
    scope: &TargetScope<'_>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    // `off` (the default) never reaches the broker. `shadow` only warms it and reports health,
    // so its tools still take the legacy path below. `on` maps the same names and shapes onto the
    // loopback contract; `browser.cast`, `browser.click` and `browser.type` are deliberately not
    // in this set.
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
        return browser
            .broker
            .call_tool(scope.session, tool, arguments)
            .await;
    }
    // In `on` mode the broker owns the device's one browser. These verbs have no broker contract,
    // so letting them fall through to the legacy CDP path would launch a second Chrome behind the
    // broker's back and break the single-writer/limit rule. Refuse loudly instead of doing that
    // silently: cast has no §2 endpoint, and the broker has no real input endpoints for click/type.
    if browser.broker.mode == BrowseMode::On
        && matches!(tool, "browser.cast" | "browser.click" | "browser.type")
    {
        eprintln!(
            "summrise-device: {tool} refused while SUMMRISE_BROWSE_BROKER=on: \
             the broker owns the only browser"
        );
        return Err(ToolError::Refused(format!(
            "{tool}: unavailable while the browse broker is `on`; set \
             SUMMRISE_BROWSE_BROKER=off to use the legacy CDP path"
        )));
    }
    match tool {
        "browser.list" => {
            let targets = browser
                .list_for_scope(scope)
                .await
                .map_err(|error| browser_refused(tool, error))?;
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
            let target = match scope.holder {
                Some(holder) => {
                    browser
                        .open_attributed(
                            &arguments.url,
                            scope.session.map(str::to_owned),
                            holder.clone(),
                            scope.task.cloned(),
                        )
                        .await
                }
                None => {
                    browser
                        .open_owned(&arguments.url, scope.session.map(str::to_owned))
                        .await
                }
            }
            .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({ "target": target, "url": arguments.url }).to_string())
        }
        "browser.navigate" => {
            let arguments: BrowserNavigateArgs = parse(arguments, tool)?;
            let target = target_for(browser, scope, Some(&arguments.target), tool).await?;
            browser
                .navigate(&target, &arguments.url)
                .await
                .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({ "navigated": true, "url": arguments.url }).to_string())
        }
        "browser.eval" => {
            let arguments: BrowserEvalArgs = parse(arguments, tool)?;
            let target = target_for(browser, scope, Some(&arguments.target), tool).await?;
            let result = browser
                .eval(&target, &arguments.expression)
                .await
                .map_err(|error| browser_refused(tool, error))?;
            let mut value = json!({ "type": result.kind });
            if let Some(result) = result.value {
                value["value"] = result;
            }
            Ok(value.to_string())
        }
        "browser.click" => {
            let arguments: BrowserClickArgs = parse(arguments, tool)?;
            validate_selector(&arguments.selector).map_err(|error| browser_refused(tool, error))?;
            let target = target_for(browser, scope, arguments.target.as_deref(), tool).await?;
            let button = MouseButton::from(arguments.button);
            let receipt = browser
                .click_target(&target, &arguments.selector, button)
                .await
                .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({
                "clicked": true,
                "target": receipt.target,
                "selector": receipt.selector,
                "button": receipt.button.as_str(),
                "x": receipt.x,
                "y": receipt.y,
            })
            .to_string())
        }
        "browser.type" => {
            let arguments: BrowserTypeArgs = parse(arguments, tool)?;
            validate_selector(&arguments.selector).map_err(|error| browser_refused(tool, error))?;
            validate_text(&arguments.text).map_err(|error| browser_refused(tool, error))?;
            let target = target_for(browser, scope, arguments.target.as_deref(), tool).await?;
            let receipt = browser
                .type_target(
                    &target,
                    &arguments.selector,
                    &arguments.text,
                    arguments.submit,
                )
                .await
                .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({
                "typed": true,
                "target": receipt.target,
                "selector": receipt.selector,
                "submit": receipt.submit,
            })
            .to_string())
        }
        "browser.screenshot" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let target = target_for(browser, scope, Some(&arguments.target), tool).await?;
            let screenshot = browser
                .screenshot(&target)
                .await
                .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({
                "format": "png",
                "data": screenshot.data,
                "bytes": screenshot.bytes,
            })
            .to_string())
        }
        "browser.cast" => {
            let arguments: BrowserTargetArgs = parse(arguments, tool)?;
            let target = target_for(browser, scope, Some(&arguments.target), tool).await?;
            let frame = browser
                .cast(&target)
                .await
                .map_err(|error| browser_refused(tool, error))?;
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
            let target = target_for(browser, scope, Some(&arguments.target), tool).await?;
            browser
                .close(&target)
                .await
                .map_err(|error| browser_refused(tool, error))?;
            Ok(json!({ "closed": true }).to_string())
        }
        "browser.shutdown" => {
            // B2/M1: shutdown destroys every page in the browser. Every live target and every
            // ownership row must pass the same holder AND task attribution as a direct page
            // action for this caller's scope: an operator-held page, another task's page, or a
            // handed-over task's remaining AI-owned page blocks the AI's shutdown (fail closed).
            match browser.shutdown_refusal(scope).await {
                Some(super::registry::ShutdownRefusal::NotOwned) => {
                    return Err(declined(
                        "session_not_owned",
                        format!(
                            "{tool}: session_not_owned: the browser holds pages this caller may \
                             not operate; close only your own targets instead of shutting down"
                        ),
                    ))
                }
                Some(super::registry::ShutdownRefusal::TaskMismatch) => {
                    return Err(declined(
                        "task_session_mismatch",
                        format!(
                            "{tool}: task_session_mismatch: the browser holds pages of another \
                             task or of a handed-over task; close only your own targets instead \
                             of shutting down"
                        ),
                    ))
                }
                None => {}
            }
            let stopped = browser.shutdown().await;
            Ok(json!({ "stopped": stopped }).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the browser capability does not declare this tool"
        ))),
    }
}

/// Resolve the target for one page tool, with the caller's ownership scope, and render a
/// resolution refusal in the closed error shape.
async fn target_for(
    browser: &BrowserRegistry,
    scope: &TargetScope<'_>,
    explicit: Option<&str>,
    tool: &str,
) -> Result<String, ToolError> {
    browser
        .resolve_target(scope, explicit)
        .await
        .map_err(|error| target_refused(tool, error))
}

/// A named browser refusal: tool-level `isError` with `structuredContent {code}` and the closed
/// kind on the audit end row / `call.denied` reason.
pub(super) fn declined(kind: &'static str, message: String) -> ToolError {
    ToolError::Declined {
        kind,
        message,
        data: Some(json!({ "code": kind })),
    }
}

/// Why a target could not be resolved, in the closed error shape.
///
/// An omitted target with several candidates is the "ambiguous target" case: it is a malformed
/// call for this page, answered JSON-RPC `-32602` naming `target_required`. A missing target
/// (`target_unknown`), a foreign holder (`session_not_owned`) and another task's target
/// (`task_session_mismatch`) are tool-level refusals with a structured code.
pub(super) fn target_refused(tool: &str, error: TargetError) -> ToolError {
    match error {
        TargetError::Required { candidates } => ToolError::Arguments(format!(
            "{tool}: target_required: {candidates} page targets are open for this task or holder; \
             pass `target` from browser.list"
        )),
        TargetError::Unknown { explicit: true } => declined(
            "target_unknown",
            format!(
                "{tool}: target_unknown: the target is not an open page in this browser; use \
                 browser.list"
            ),
        ),
        TargetError::Unknown { explicit: false } => declined(
            "target_unknown",
            format!(
                "{tool}: target_unknown: no page target is open for this task or holder; open \
                 one with browser.open"
            ),
        ),
        TargetError::NotOwned => declined(
            "session_not_owned",
            format!(
                "{tool}: session_not_owned: the target belongs to another holder; only its \
                 holder may act on it"
            ),
        ),
        TargetError::TaskMismatch => declined(
            "task_session_mismatch",
            format!(
                "{tool}: task_session_mismatch: the target belongs to another task; use a \
                 target owned by this task or omit `target`"
            ),
        ),
        TargetError::Browser(error) => browser_refused(tool, error),
    }
}

/// Map a browser failure to the MCP refusal shape.
///
/// The browser's named action failures (`selector_invalid`, `element_not_found`,
/// `element_not_interactable`, `element_not_editable`, `target_unknown`) and ownership
/// (foreign target) are tool-level refusals carrying the closed code; text that exceeds the byte
/// cap is an argument error naming only its size; every device/transport failure keeps the
/// existing `refused` shape with the tool prefix. A selector is echoed bounded to
/// [`SELECTOR_ECHO_MAX_CHARS`] and the typed text is never echoed anywhere.
pub(super) fn browser_refused(tool: &str, error: BrowserError) -> ToolError {
    match error {
        BrowserError::SelectorInvalid { selector } => declined(
            "selector_invalid",
            format!(
                "{tool}: selector_invalid: the selector {selector:?} is invalid; it must be 1 \
                 to {SELECTOR_MAX_CHARS} characters with no control characters, valid CSS and \
                 match an element"
            ),
        ),
        BrowserError::ElementNotFound { selector } => declined(
            "element_not_found",
            format!(
                "{tool}: element_not_found: no element matches the selector {selector:?} \
                 within {ELEMENT_WAIT_MS} ms"
            ),
        ),
        BrowserError::ElementNotInteractable { selector } => declined(
            "element_not_interactable",
            format!(
                "{tool}: element_not_interactable: the element matching the selector \
                 {selector:?} is not visible and interactable within {ELEMENT_WAIT_MS} ms"
            ),
        ),
        BrowserError::ElementNotEditable { selector } => declined(
            "element_not_editable",
            format!(
                "{tool}: element_not_editable: the element matching the selector {selector:?} \
                 is not an editable text field or contenteditable element"
            ),
        ),
        BrowserError::UnknownTarget => declined(
            "target_unknown",
            format!(
                "{tool}: target_unknown: the target is not an open page in this browser; use \
                 browser.list"
            ),
        ),
        BrowserError::TargetSessionMismatch => declined(
            "session_not_owned",
            format!(
                "{tool}: session_not_owned: the target belongs to another holder; only its \
                 holder may act on it"
            ),
        ),
        BrowserError::TextTooLong { bytes, max } => ToolError::Arguments(format!(
            "{tool}: text_too_long: the text is {bytes} bytes; the cap is {max} bytes"
        )),
        other => ToolError::Refused(format!("{tool}: {other}")),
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

/// The `button` argument of `browser.click`: the three mouse buttons the schema declares.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ClickButton {
    /// The primary button; the default when `button` is omitted.
    #[default]
    Left,
    /// The secondary button.
    Right,
    /// The auxiliary button.
    Middle,
}

impl From<ClickButton> for MouseButton {
    fn from(button: ClickButton) -> MouseButton {
        match button {
            ClickButton::Left => MouseButton::Left,
            ClickButton::Right => MouseButton::Right,
            ClickButton::Middle => MouseButton::Middle,
        }
    }
}

/// The arguments `browser.click` takes. `target` is optional: omitted resolves only when exactly
/// one page target belongs to the caller's task/holder scope.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserClickArgs {
    #[serde(default)]
    pub(super) target: Option<String>,
    pub(super) selector: String,
    #[serde(default)]
    pub(super) button: ClickButton,
}

/// The arguments `browser.type` takes. `target` is optional with the same resolution rule as
/// `browser.click`; the text is payload and is never echoed.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BrowserTypeArgs {
    #[serde(default)]
    pub(super) target: Option<String>,
    pub(super) selector: String,
    pub(super) text: String,
    #[serde(default)]
    pub(super) submit: bool,
}
