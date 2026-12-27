//! `browser.click` / `browser.type`: validation, refusal mapping, target ownership resolution and
//! real-Chrome interactions (mouse buttons, scroll-into-view, unicode typing, submit, empty text,
//! contenteditable and the named element failures).

use super::fixtures::*;
use super::*;

use base64::Engine as _;
use serde_json::json;
use summrise_core::may_operate_session;

use super::super::tools::{browser_refused, target_refused};
use crate::mcp::ToolError;

fn error_summary(error: ToolError) -> String {
    match error {
        ToolError::Arguments(message)
        | ToolError::ArgumentsNamed { message, .. }
        | ToolError::Refused(message)
        | ToolError::Internal(message)
        | ToolError::ExecutedFailure { message, .. } => message,
        ToolError::Declined { kind, message, .. } => format!("declined {kind}: {message}"),
    }
}

fn result_summary(result: Result<String, ToolError>) -> String {
    match result {
        Ok(text) => format!("ok: {text}"),
        Err(error) => error_summary(error),
    }
}

/// One fixture page with a clickable button, right/middle targets, a form (input + submit), a
/// contenteditable editor, a plain div, a disabled input, a hidden button and a far-below button.
///
/// The page records every observed interaction in `window.__log`, which tests read back through
/// `browser.eval`; nothing is hardcoded by the device.
fn actions_page() -> String {
    let html = r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<title>SUMMRISE_ACTIONS_OK</title>
<style>
  body { margin: 0; font-family: sans-serif; }
  button, input, #plain, #editor { display: inline-block; margin: 12px; padding: 8px 12px; font-size: 16px; width: 160px; height: 32px; }
  #far { margin-top: 2400px; }
</style>
</head>
<body>
<button id="btn">Click me</button>
<button id="btn-right">Right</button>
<button id="btn-middle">Middle</button>
<form id="form">
  <input id="name" type="text" value="old">
  <button id="submit-btn" type="submit">Send</button>
</form>
<div id="editor" contenteditable="true">old editor</div>
<div id="plain">not editable</div>
<input id="disabled" disabled value="disabled">
<button id="hidden" style="display:none">hidden</button>
<div id="far"><button id="far-btn">Far away</button></div>
<script>
window.__log = {
  left: 0, far: 0, right: 0, middle: 0, mousedown: [],
  last: null, input: 0, enter: 0, submit: 0, submitted: null
};
document.getElementById('btn').addEventListener('click', function (event) {
  window.__log.left += 1;
  window.__log.last = { x: event.clientX, y: event.clientY, button: event.button };
});
document.getElementById('far-btn').addEventListener('click', function (event) {
  window.__log.far += 1;
  window.__log.last = { x: event.clientX, y: event.clientY, button: event.button };
});
document.getElementById('btn-right').addEventListener('mousedown', function (event) {
  window.__log.right += 1;
  window.__log.mousedown.push(event.button);
});
document.getElementById('btn-right').addEventListener('contextmenu', function (event) {
  event.preventDefault();
});
document.getElementById('btn-middle').addEventListener('mousedown', function (event) {
  window.__log.middle += 1;
  window.__log.mousedown.push(event.button);
});
document.getElementById('name').addEventListener('input', function () {
  window.__log.input += 1;
});
document.getElementById('name').addEventListener('keydown', function (event) {
  if (event.key === 'Enter') { window.__log.enter += 1; }
});
document.getElementById('editor').addEventListener('input', function () {
  window.__log.input += 1;
});
document.getElementById('form').addEventListener('submit', function (event) {
  event.preventDefault();
  window.__log.submit += 1;
  window.__log.submitted = document.getElementById('name').value;
});
</script>
</body>
</html>"#;
    format!(
        "data:text/html;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(html)
    )
}

async fn eval_value(registry: &BrowserRegistry, target: &str, expression: &str) -> Value {
    registry
        .eval(target, expression)
        .await
        .expect("the fixture page evaluates")
        .value
        .unwrap_or(Value::Null)
}

fn args(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn task(id: &str) -> TaskId {
    TaskId::parse(id).expect("a valid task id")
}

fn scope<'a>(
    holder: &'a Holder,
    task: Option<&'a TaskId>,
    session: Option<&'a str>,
) -> TargetScope<'a> {
    TargetScope {
        holder: Some(holder),
        task,
        session,
    }
}

#[test]
fn selector_and_text_validation_is_bounded_and_never_echoes_control_or_payload() {
    assert!(validate_selector("#submit-btn").is_ok());
    assert!(validate_selector(&"a".repeat(SELECTOR_MAX_CHARS)).is_ok());
    assert!(validate_text("héllo 世界 🚀").is_ok());
    assert!(validate_text(&"x".repeat(TEXT_MAX_BYTES)).is_ok());

    for bad in ["", &"a".repeat(SELECTOR_MAX_CHARS + 1)] {
        let error = validate_selector(bad).expect_err("an out-of-bounds selector is invalid");
        assert!(
            matches!(error, BrowserError::SelectorInvalid { .. }),
            "{error:?}"
        );
    }
    let control = validate_selector("a\nb").expect_err("a control character is invalid");
    let control_text = control.to_string();
    assert!(
        !control_text.contains('\n'),
        "no raw control byte: {control_text:?}"
    );

    let long = "z".repeat(2_000);
    let error = validate_selector(&long).expect_err("an over-long selector is invalid");
    let text = error.to_string();
    assert!(
        text.chars().count() < 400,
        "the over-long selector is echoed bounded, not in full: {} chars",
        text.chars().count()
    );
    let echoed = selector_echo(&format!("a{}b", "\u{0007}".repeat(20)));
    assert!(
        echoed.chars().count() <= SELECTOR_ECHO_MAX_CHARS,
        "the diagnostic selector is bounded: {echoed:?}"
    );
    assert!(
        !echoed.chars().any(char::is_control),
        "control bytes are scrubbed"
    );
    let huge = selector_echo(&"q".repeat(SELECTOR_MAX_CHARS));
    assert_eq!(huge.chars().count(), SELECTOR_ECHO_MAX_CHARS);
    assert!(huge.ends_with('…'));

    // 8192 bytes is the cap: 4096 two-byte characters pass, 8193 bytes do not, and the refusal
    // names the size never the content.
    assert!(validate_text(&"é".repeat(4096)).is_ok());
    let secret = "SENTINEL-TYPED-TEXT";
    let too_long = format!("{secret}{}", "x".repeat(TEXT_MAX_BYTES));
    let error = validate_text(&too_long).expect_err("over-cap text is refused");
    assert!(
        matches!(error, BrowserError::TextTooLong { .. }),
        "{error:?}"
    );
    let text = error.to_string();
    assert!(
        text.contains(&format!("{} bytes", too_long.len())) && text.contains("8192"),
        "the refusal names the byte size and cap: {text}"
    );
    assert!(
        !text.contains(secret),
        "the typed text is never echoed: {text}"
    );
}

#[test]
fn browser_refusals_use_closed_codes_and_never_echo_typed_text() {
    fn declined(error: ToolError) -> (&'static str, String, Value) {
        match error {
            ToolError::Declined {
                kind,
                message,
                data,
            } => (kind, message, data.unwrap_or(Value::Null)),
            other => panic!("expected a closed refusal, got {}", error_summary(other)),
        }
    }

    let (kind, message, data) = declined(browser_refused(
        "browser.click",
        BrowserError::SelectorInvalid {
            selector: "a\nb".to_owned(),
        },
    ));
    assert_eq!(kind, "selector_invalid");
    assert_eq!(data["code"], "selector_invalid");
    assert!(
        message.starts_with("browser.click: selector_invalid: "),
        "{message}"
    );
    assert!(
        !message.contains('\n'),
        "control bytes never reach the message"
    );

    for (error, expected) in [
        (
            BrowserError::ElementNotFound {
                selector: "#gap".to_owned(),
            },
            "element_not_found",
        ),
        (
            BrowserError::ElementNotInteractable {
                selector: "#disabled".to_owned(),
            },
            "element_not_interactable",
        ),
        (
            BrowserError::ElementNotEditable {
                selector: "#plain".to_owned(),
            },
            "element_not_editable",
        ),
        (BrowserError::UnknownTarget, "target_unknown"),
        (BrowserError::TargetSessionMismatch, "session_not_owned"),
    ] {
        let (kind, message, data) = declined(browser_refused("browser.type", error));
        assert_eq!(kind, expected);
        assert_eq!(data["code"], expected);
        assert!(
            message.starts_with(&format!("browser.type: {expected}: ")),
            "the sentence names the closed kind first: {message}"
        );
    }

    let (kind, _message, data) = declined(browser_refused(
        "browser.type",
        BrowserError::ElementNotFound {
            selector: "#gap".to_owned(),
        },
    ));
    assert_eq!(kind, "element_not_found");
    assert_eq!(data["code"], "element_not_found");

    // Over-cap text is the argument error class: -32602, size only, never the payload.
    let secret = "SECRET-TYPED-VALUE";
    let error = browser_refused(
        "browser.type",
        BrowserError::TextTooLong {
            bytes: TEXT_MAX_BYTES + 7,
            max: TEXT_MAX_BYTES,
        },
    );
    match error {
        ToolError::Arguments(message) => {
            assert!(
                message.starts_with("browser.type: text_too_long: "),
                "{message}"
            );
            assert!(message.contains("8199 bytes") && message.contains("8192 bytes"));
            assert!(!message.contains(secret));
        }
        other => panic!(
            "over-cap text is an argument error, got {}",
            error_summary(other)
        ),
    }

    // A device/transport failure keeps the existing refused shape.
    assert!(matches!(
        browser_refused("browser.eval", BrowserError::Stopped),
        ToolError::Refused(message) if message.starts_with("browser.eval: the browser is stopped")
    ));
}

#[test]
fn target_refusals_name_the_closed_code_and_the_ambiguous_target_is_an_argument_error() {
    let ambiguous = target_refused("browser.click", TargetError::Required { candidates: 2 });
    match ambiguous {
        ToolError::Arguments(message) => {
            assert!(
                message.starts_with("browser.click: target_required: "),
                "{message}"
            );
            assert!(message.contains("2 page targets"), "{message}");
            assert!(message.contains("browser.list"), "{message}");
        }
        other => panic!("ambiguous target is -32602, got {}", error_summary(other)),
    }

    let unknown_explicit =
        match target_refused("browser.click", TargetError::Unknown { explicit: true }) {
            ToolError::Declined {
                kind,
                message,
                data,
            } => (kind, message, data.unwrap_or(Value::Null)),
            other => panic!("expected declined, got {}", error_summary(other)),
        };
    assert_eq!(unknown_explicit.0, "target_unknown");
    assert_eq!(unknown_explicit.2["code"], "target_unknown");
    assert!(unknown_explicit
        .1
        .contains("not an open page in this browser"));

    let unknown_omitted =
        match target_refused("browser.type", TargetError::Unknown { explicit: false }) {
            ToolError::Declined {
                kind,
                message,
                data,
            } => (kind, message, data.unwrap_or(Value::Null)),
            other => panic!("expected declined, got {}", error_summary(other)),
        };
    assert_eq!(unknown_omitted.0, "target_unknown");
    assert_eq!(unknown_omitted.2["code"], "target_unknown");
    assert!(unknown_omitted
        .1
        .contains("no page target is open for this task or holder"));

    for (error, kind) in [
        (TargetError::NotOwned, "session_not_owned"),
        (TargetError::TaskMismatch, "task_session_mismatch"),
    ] {
        match target_refused("browser.click", error) {
            ToolError::Declined {
                kind: got,
                message,
                data,
            } => {
                assert_eq!(got, kind);
                assert_eq!(data.unwrap_or(Value::Null)["code"], kind);
                assert!(
                    message.starts_with(&format!("browser.click: {kind}: ")),
                    "{message}"
                );
            }
            other => panic!("expected declined, got {}", error_summary(other)),
        }
    }
}

#[tokio::test]
async fn explicit_target_ownership_and_task_scope_are_enforced_without_launching_chrome() {
    let Some((_dir, _data, registry)) = fixture("browser-actions-ownership") else {
        return;
    };
    let install = Holder::install();
    let token = Holder::direct_token("tok-1", &"a".repeat(64));
    let page_holder = Holder::page(&"b".repeat(64), &"c".repeat(32));
    let task_a = task("task-0123456789abcdef-abcdef-1");
    let task_b = task("task-0123456789abcdef-abcdef-2");
    {
        let mut owners = registry.target_owners.lock().expect("ownership table");
        owners.insert(
            "t-install-a".to_owned(),
            TargetOwner {
                holder: install.clone(),
                task: Some(task_a.clone()),
                session: None,
            },
        );
        owners.insert(
            "t-token".to_owned(),
            TargetOwner {
                holder: token.clone(),
                task: None,
                session: Some("session-t".to_owned()),
            },
        );
    }

    // Explicit targets need no live browser to be ownership-checked.
    let install_task_a = scope(&install, Some(&task_a), None);
    let install_task_b = scope(&install, Some(&task_b), None);
    let token_scope = scope(&token, None, None);
    let page_scope = scope(&page_holder, None, None);

    assert_eq!(
        registry
            .resolve_target(&install_task_a, Some("t-install-a"))
            .await
            .expect("the task's holder may act on its page"),
        "t-install-a"
    );
    assert!(matches!(
        registry
            .resolve_target(&install_task_b, Some("t-install-a"))
            .await,
        Err(TargetError::TaskMismatch)
    ));
    assert!(matches!(
        registry
            .resolve_target(&token_scope, Some("t-install-a"))
            .await,
        Err(TargetError::NotOwned)
    ));
    assert!(matches!(
        registry.resolve_target(&page_scope, Some("t-token")).await,
        Err(TargetError::NotOwned)
    ));
    assert_eq!(
        registry
            .resolve_target(&token_scope, Some("t-token"))
            .await
            .expect("the token holder may act on its own page"),
        "t-token"
    );

    // An unowned id is legacy Machine work: an Owner-side door may reach it (and the browser then
    // answers target_unknown); a client credential may not.
    assert_eq!(
        registry
            .resolve_target(&install_task_a, Some("ghost"))
            .await
            .expect("an Owner-side door reaches the unknown check"),
        "ghost"
    );
    assert!(matches!(
        registry.resolve_target(&token_scope, Some("ghost")).await,
        Err(TargetError::NotOwned)
    ));

    // With no browser running and no explicit target there is no page to pick, and no Chrome is
    // launched to discover that.
    assert!(matches!(
        registry.resolve_target(&install_task_a, None).await,
        Err(TargetError::Unknown { explicit: false })
    ));
    assert!(
        matches!(registry.browser.try_lock(), Ok(slot) if slot.is_none()),
        "omitted-target resolution must not start the browser"
    );
}

#[tokio::test]
async fn click_dispatches_real_mouse_events_for_left_right_and_middle() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-click") else {
        return;
    };
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");

    let left = registry
        .click_target(&target, "#btn", MouseButton::Left)
        .await
        .expect("the left click dispatches");
    assert_eq!(left.target, target);
    assert_eq!(left.selector, "#btn");
    assert_eq!(left.button, MouseButton::Left);
    assert_eq!(
        eval_value(&registry, &target, "window.__log.left").await,
        json!(1),
        "the page's click handler ran once"
    );
    let last = eval_value(&registry, &target, "window.__log.last").await;
    assert_eq!(
        last["button"],
        json!(0),
        "a left click reports pointer button 0: {last}"
    );
    assert!(
        (last["x"].as_f64().unwrap() - left.x).abs() <= 1.5
            && (last["y"].as_f64().unwrap() - left.y).abs() <= 1.5,
        "the page saw the click at the receipt's coordinates: receipt=({}, {}) last={last}",
        left.x,
        left.y
    );

    let right = registry
        .click_target(&target, "#btn-right", MouseButton::Right)
        .await
        .expect("the right click dispatches");
    assert_eq!(right.button, MouseButton::Right);
    assert_eq!(
        eval_value(&registry, &target, "window.__log.right").await,
        json!(1),
        "the right button's mousedown ran"
    );
    assert_eq!(
        eval_value(
            &registry,
            &target,
            "window.__log.mousedown[window.__log.mousedown.length - 1]"
        )
        .await,
        json!(2),
        "a right click reports pointer button 2"
    );

    let middle = registry
        .click_target(&target, "#btn-middle", MouseButton::Middle)
        .await
        .expect("the middle click dispatches");
    assert_eq!(middle.button, MouseButton::Middle);
    assert_eq!(
        eval_value(&registry, &target, "window.__log.middle").await,
        json!(1),
        "the middle button's mousedown ran"
    );
    assert_eq!(
        eval_value(
            &registry,
            &target,
            "window.__log.mousedown[window.__log.mousedown.length - 1]"
        )
        .await,
        json!(1),
        "a middle click reports pointer button 1"
    );
}

#[tokio::test]
async fn click_scrolls_a_far_element_into_view_before_dispatching() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-click-scroll") else {
        return;
    };
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");

    let before = eval_value(&registry, &target, "window.scrollY").await;
    assert_eq!(before, json!(0), "the fixture starts at the top");
    let receipt = registry
        .click_target(&target, "#far-btn", MouseButton::Left)
        .await
        .expect("the far button is scrolled into view and clicked");
    let inner_height = eval_value(&registry, &target, "window.innerHeight")
        .await
        .as_f64()
        .expect("innerHeight is a number");
    assert!(
        receipt.y >= 0.0 && receipt.y <= inner_height,
        "the clicked point is inside the viewport after scrolling: y={} innerHeight={inner_height}",
        receipt.y
    );
    assert_eq!(
        eval_value(&registry, &target, "window.__log.far").await,
        json!(1),
        "the far button received the click"
    );
    assert!(
        eval_value(&registry, &target, "window.scrollY")
            .await
            .as_f64()
            .is_some_and(|scroll| scroll > 0.0),
        "the page actually scrolled"
    );
}

#[tokio::test]
async fn click_reports_invalid_missing_and_noninteractable_elements() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-click-errors") else {
        return;
    };
    let registry = registry.with_element_wait_ms(120);
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");

    let invalid = registry
        .click_target(&target, "[", MouseButton::Left)
        .await
        .expect_err("a syntactically invalid selector is refused");
    assert!(
        matches!(invalid, BrowserError::SelectorInvalid { .. }),
        "{invalid:?}"
    );

    let missing = registry
        .click_target(&target, "#does-not-exist", MouseButton::Left)
        .await
        .expect_err("a selector with no match times out as element_not_found");
    assert!(
        matches!(missing, BrowserError::ElementNotFound { .. }),
        "{missing:?}"
    );
    assert!(missing.to_string().contains("#does-not-exist"));

    let disabled = registry
        .click_target(&target, "#disabled", MouseButton::Left)
        .await
        .expect_err("a disabled input never becomes interactable");
    assert!(
        matches!(disabled, BrowserError::ElementNotInteractable { .. }),
        "{disabled:?}"
    );

    let hidden = registry
        .click_target(&target, "#hidden", MouseButton::Left)
        .await
        .expect_err("a display:none element never becomes interactable");
    assert!(
        matches!(hidden, BrowserError::ElementNotInteractable { .. }),
        "{hidden:?}"
    );

    // Nothing above fabricated a click.
    assert_eq!(
        eval_value(&registry, &target, "window.__log.left").await,
        json!(0)
    );

    // A closed target is target_unknown through the tool mapping.
    registry.close(&target).await.expect("the tab closes");
    let closed = registry
        .click_target(&target, "#btn", MouseButton::Left)
        .await
        .expect_err("a closed target is unknown");
    assert!(matches!(closed, BrowserError::UnknownTarget), "{closed:?}");
    match browser_refused("browser.click", closed) {
        ToolError::Declined { kind, message, .. } => {
            assert_eq!(kind, "target_unknown");
            assert!(
                message.starts_with("browser.click: target_unknown: "),
                "{message}"
            );
        }
        other => panic!("expected target_unknown, got {}", error_summary(other)),
    }
}

#[tokio::test]
async fn type_replaces_selection_with_unicode_and_fires_native_input_events() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-type") else {
        return;
    };
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");
    let typed = "héllo 世界 🚀";

    let receipt = registry
        .type_target(&target, "#name", typed, false)
        .await
        .expect("the text is typed");
    assert_eq!(receipt.target, target);
    assert_eq!(receipt.selector, "#name");
    assert!(!receipt.submit);
    assert_eq!(
        eval_value(&registry, &target, "document.getElementById('name').value").await,
        json!(typed),
        "the whole typed text (including unicode) replaced the selected value"
    );
    assert!(
        eval_value(&registry, &target, "window.__log.input")
            .await
            .as_u64()
            .is_some_and(|events| events >= 1),
        "native input events reached the page"
    );
    assert_eq!(
        eval_value(&registry, &target, "window.__log.submit").await,
        json!(0),
        "typing without submit does not submit"
    );

    // Typing again replaces the selected content; it never appends to the old value.
    registry
        .type_target(&target, "#name", "second", false)
        .await
        .expect("the second text is typed");
    assert_eq!(
        eval_value(&registry, &target, "document.getElementById('name').value").await,
        json!("second")
    );
}

#[tokio::test]
async fn type_submit_sends_enter_and_empty_text_clears_the_selection() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-type-submit") else {
        return;
    };
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");

    let receipt = registry
        .type_target(&target, "#name", "submitted value", true)
        .await
        .expect("the text is typed and Enter is sent");
    assert!(receipt.submit);
    assert_eq!(
        eval_value(&registry, &target, "window.__log.submit").await,
        json!(1),
        "Enter submitted the form once"
    );
    assert_eq!(
        eval_value(&registry, &target, "window.__log.submitted").await,
        json!("submitted value"),
        "the form saw the typed value"
    );
    assert!(
        eval_value(&registry, &target, "window.__log.enter")
            .await
            .as_u64()
            .is_some_and(|enters| enters >= 1),
        "the page's Enter keydown handler ran"
    );
    assert_eq!(
        eval_value(&registry, &target, "document.getElementById('name').value").await,
        json!("submitted value")
    );

    // Empty text replaces the selected content with nothing and fires native input events.
    let inputs_before = eval_value(&registry, &target, "window.__log.input")
        .await
        .as_u64()
        .unwrap_or(0);
    registry
        .type_target(&target, "#name", "", false)
        .await
        .expect("empty text clears the selection");
    assert_eq!(
        eval_value(&registry, &target, "document.getElementById('name').value").await,
        json!(""),
        "empty text clears the selected value"
    );
    assert!(
        eval_value(&registry, &target, "window.__log.input")
            .await
            .as_u64()
            .is_some_and(|inputs| inputs > inputs_before),
        "clearing fires a native input event"
    );
}

#[tokio::test]
async fn type_handles_contenteditable_and_refuses_non_editable_elements() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-type-editable") else {
        return;
    };
    let registry = registry.with_element_wait_ms(120);
    let page = actions_page();
    let target = registry.open(&page).await.expect("the fixture page opens");

    registry
        .type_target(&target, "#editor", "edited ✓", false)
        .await
        .expect("a contenteditable element accepts text");
    assert_eq!(
        eval_value(
            &registry,
            &target,
            "document.getElementById('editor').textContent"
        )
        .await,
        json!("edited ✓")
    );

    for selector in ["#plain", "#btn"] {
        let refused = registry
            .type_target(&target, selector, "no", false)
            .await
            .expect_err("a non-editable element is refused");
        assert!(
            matches!(refused, BrowserError::ElementNotEditable { .. }),
            "{selector}: {refused:?}"
        );
    }
    let missing = registry
        .type_target(&target, "#empty", "no", false)
        .await
        .expect_err("a missing selector times out");
    assert!(
        matches!(missing, BrowserError::ElementNotFound { .. }),
        "{missing:?}"
    );
    assert_eq!(
        eval_value(&registry, &target, "window.__log.input").await,
        json!(1),
        "only the contenteditable edit fired an input event"
    );
}

#[tokio::test]
async fn omitted_target_resolves_only_within_the_callers_task_or_holder() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-omitted-target") else {
        return;
    };
    let install = Holder::install();
    let token = Holder::direct_token("tok-2", &"d".repeat(64));
    let task_a = task("task-0123456789abcdef-abcdef-1");
    let task_b = task("task-0123456789abcdef-abcdef-2");
    let page = actions_page();

    let a1 = registry
        .open_attributed(&page, None, install.clone(), Some(task_a.clone()))
        .await
        .expect("task A opens its first tab");
    let a2 = registry
        .open_attributed(&page, None, install.clone(), Some(task_a.clone()))
        .await
        .expect("task A opens its second tab");
    let b1 = registry
        .open_attributed(&page, None, install.clone(), Some(task_b.clone()))
        .await
        .expect("task B opens its tab");
    let token_tab = registry
        .open_attributed(&page, None, token.clone(), None)
        .await
        .expect("the token holder opens its own tab");

    let scope_a = scope(&install, Some(&task_a), None);
    let scope_b = scope(&install, Some(&task_b), None);
    let scope_token = scope(&token, None, None);

    // Two tabs in task A: omitted target is ambiguous (`target_required`, -32602 through the tool).
    assert!(matches!(
        registry.resolve_target(&scope_a, None).await,
        Err(TargetError::Required { candidates: 2 })
    ));
    match call(
        &registry,
        None,
        "browser.click",
        args(json!({ "selector": "#btn" })),
    )
    .await
    {
        Err(ToolError::Arguments(message)) => {
            assert!(message.contains("target_required"), "{message}");
        }
        other => panic!(
            "expected target_required as -32602, got {}",
            result_summary(other)
        ),
    }

    // Task B's single tab is selected for task B, not task A's tabs and not the token's tab.
    assert_eq!(
        registry
            .resolve_target(&scope_b, None)
            .await
            .expect("task B has exactly one tab"),
        b1
    );
    assert_eq!(
        registry
            .resolve_target(&scope_token, None)
            .await
            .expect("the token holder has exactly one tab"),
        token_tab
    );

    // Close one of task A's tabs: the remaining one is the single target and the click reaches it.
    registry.close(&a2).await.expect("the second tab closes");
    assert_eq!(
        registry
            .resolve_target(&scope_a, None)
            .await
            .expect("task A now has exactly one tab"),
        a1
    );
    let receipt = registry
        .click_target(&a1, "#btn", MouseButton::Left)
        .await
        .expect("the resolved target clicks");
    assert_eq!(receipt.target, a1);
    assert_eq!(
        eval_value(&registry, &a1, "window.__log.left").await,
        json!(1)
    );

    // A caller with no page of its own sees no candidate: another holder's tab never leaks in.
    let other = Holder::direct_token("tok-3", &"e".repeat(64));
    let other_scope = scope(&other, None, None);
    assert!(matches!(
        registry.resolve_target(&other_scope, None).await,
        Err(TargetError::Unknown { explicit: false })
    ));
    assert!(matches!(
        registry.resolve_target(&other_scope, Some(&a1)).await,
        Err(TargetError::NotOwned)
    ));
    // The owner door may act on the local tab through an explicit target.
    assert_eq!(
        registry
            .resolve_target(
                &TargetScope {
                    holder: Some(&Holder::panel()),
                    task: None,
                    session: None,
                },
                Some(&a1),
            )
            .await
            .expect("the page operator is an Owner-side door"),
        a1
    );
}

#[tokio::test]
async fn a_token_holder_cannot_see_or_close_a_machine_page_through_browser_list() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-actions-list-scope") else {
        return;
    };
    let install = Holder::install();
    let token = Holder::direct_token("tok-4", &"f".repeat(64));
    let page = actions_page();
    let machine_tab = registry
        .open_attributed(&page, None, install.clone(), None)
        .await
        .expect("the install holder opens a machine tab");
    let token_tab = registry
        .open_attributed(&page, None, token.clone(), None)
        .await
        .expect("the token holder opens its own tab");

    let install_scope = scope(&install, None, None);
    let install_seen: Vec<String> = registry
        .list_for_scope(&install_scope)
        .await
        .expect("the install list reads")
        .into_iter()
        .map(|target| target.id)
        .collect();
    assert!(install_seen.contains(&machine_tab));
    assert!(
        !install_seen.contains(&token_tab),
        "a client credential's page belongs to that holder alone, even the install door may not list it"
    );

    let token_scope = scope(&token, None, None);
    let token_seen: Vec<String> = registry
        .list_for_scope(&token_scope)
        .await
        .expect("the token list reads")
        .into_iter()
        .map(|target| target.id)
        .collect();
    assert_eq!(
        token_seen,
        vec![token_tab.clone()],
        "a token sees only its own pages"
    );
    assert!(!token_seen.contains(&machine_tab));
    assert!(may_operate_session(&token, &token));
}
