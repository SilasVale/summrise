//! `browser`: the declaration. The implementation lives in `device/src/capabilities/browser.rs`.

use serde_json::{json, Value};

use crate::capabilities::{OUTPUT_CAP_BYTES, OUTPUT_MAX_BYTES};
use crate::registry::{Capability, ToolDef};

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = "The browser capability drives one headless Chrome for this machine; the first browser tool call starts it. browser.open opens a tab at a URL and waits for the document to be parsed (at most 8 tabs); browser.navigate moves a tab; browser.eval runs a JavaScript expression in it and returns the value (a result over 1 MiB is refused; the value is capped at 64 KiB by default, with max_bytes up to 1 MiB — through `/mcp/all` at most 128 KiB, with a reachable truncated/next hint — and a non-string value over the cap becomes a preview string); browser.click clicks the first element matching a CSS selector (left, right or middle; it waits up to 3 s for the element to become visible and interactable, then scrolls it into view and dispatches a real mouse press and release); browser.type focuses and selects the first element matching a CSS selector and inserts text (at most 8192 bytes; submit sends Enter), replacing the selected content; browser.click and browser.type take an optional target — omit it only when exactly one page target is open for the task or holder; browser.screenshot returns an image content block plus a small JSON metadata block (base64 PNG inside the protocol; default at most 512 KiB and 1280 px on the longest side; full: true allows up to 8 MiB and 4096 px on the local `/mcp` door only — through `/mcp/all` full is refused because the answer would exceed the 1 MiB group mesh frame, and a scaled default carries `next: null` with a note; format: \"json\" returns the base64 JSON for non-vision clients; a capture over 8 MiB is refused); browser.cast returns the newest frame of a live screencast as base64 JPEG, which stops itself after 60 s unpolled; browser.list names the targets; browser.close closes one tab without stopping the browser, and browser.shutdown stops the browser itself, after which a later call starts it again.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "browser",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "browser.list",
            destructive: false,
            description: "Use when you need to see the open browser tabs and their targets.\n\nList the browser's targets (id, title, url, type); the first browser tool call starts headless Chrome.",
            schema: Some(list_schema),
        },
        ToolDef {
            name: "browser.open",
            destructive: true,
            description: "Use when you need to open a URL in a new headless browser tab.\n\nOpen a tab at a URL and wait for its document to be parsed; at most 8 tabs, and an open beyond that is refused.",
            schema: Some(open_schema),
        },
        ToolDef {
            name: "browser.navigate",
            destructive: true,
            description: "Use when an open browser tab should go to a different URL.\n\nNavigate one tab to a URL and wait for its document to be parsed.",
            schema: Some(navigate_schema),
        },
        ToolDef {
            name: "browser.eval",
            destructive: true,
            description: "Use when you need to evaluate JavaScript in an open browser tab and read the result.\n\nEvaluate a JavaScript expression in one tab and return its value; a result over 1 MiB is refused. The answer carries at most 64 KiB of the value by default; pass `max_bytes` (at most 1 MiB; through `/mcp/all` at most 128 KiB) for more, and a cut answer is marked `truncated` with `bytes` and a reachable `next` hint (or `next: null` with a note at the transport ceiling).",
            schema: Some(eval_schema),
        },
        ToolDef {
            name: "browser.click",
            destructive: true,
            description: "Use when you need to click an element in an open browser tab.\n\nClick the first element matching a CSS selector in one page tab: wait up to 3 s for it to become visible and interactable, scroll it into view and dispatch a real mouse press and release at its centre (left, right or middle; left by default). Omit `target` only when exactly one page target is open for this task or holder; several pages answer target_required and none answers target_unknown. The result names the target, selector, button and clicked coordinates.",
            schema: Some(click_schema),
        },
        ToolDef {
            name: "browser.type",
            destructive: true,
            description: "Use when you need to type text into an element in an open browser tab.\n\nFocus the first element matching a CSS selector and type text into it, replacing its selected content; `submit: true` sends Enter after the text. Wait up to 3 s for the element, at most 8192 bytes of text; the typed text is never returned or echoed. Omit `target` only when exactly one page target is open for this task or holder; several pages answer target_required and none answers target_unknown.",
            schema: Some(type_schema),
        },
        ToolDef {
            name: "browser.screenshot",
            destructive: false,
            description: "Use when you need a visual capture of an open browser tab to inspect or report what it shows.\n\nCapture one tab as an MCP image content block (base64 PNG inside the protocol) plus a small JSON metadata block with mime, bytes and dimensions; the default AI-facing image is capped at 512 KiB and 1280 px on the longest side (inside the 1 MiB group mesh frame), `full: true` allows up to 8 MiB and 4096 px on the local `/mcp` door only — through `/mcp/all` it is refused because the answer would exceed the group frame, and a scaled default carries `next: null` and a note instead of a full hint — and `format: \"json\"` returns the base64 PNG as a JSON text block for non-vision clients; a capture over 8 MiB is refused.",
            schema: Some(screenshot_schema),
        },
        ToolDef {
            name: "browser.cast",
            destructive: false,
            description: "Use when you need the newest frame of a live screencast of an open browser tab.\n\nThe newest frame of a live screencast of one tab, as a base64 JPEG; a frame over 8 MiB is refused, and the stream stops itself after 60 s unpolled.",
            schema: Some(cast_schema),
        },
        ToolDef {
            name: "browser.close",
            destructive: false,
            description: "Use when a browser tab is no longer needed and should be closed.\n\nClose one tab; the browser stays running and the tab id is not reused.",
            schema: Some(close_schema),
        },
        ToolDef {
            name: "browser.shutdown",
            destructive: false,
            description: "Use when you need to stop the whole headless browser this machine started.\n\nStop the browser this machine started; a later browser tool call starts it again.",
            schema: Some(shutdown_schema),
        },
    ],
};

fn list_schema() -> Value {
    json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
    })
}

fn open_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "url": {
                    "type": "string",
                    "description": "The URL to load; a data: URL works without a network. At most 8 tabs may be open."
                }
            },
            "required": ["url"],
            "additionalProperties": false
    })
}

fn navigate_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned."
                },
                "url": {
                    "type": "string",
                    "description": "The URL to navigate the tab to."
                }
            },
            "required": ["target", "url"],
            "additionalProperties": false
    })
}

fn eval_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned."
                },
                "expression": {
                    "type": "string",
                    "description": "JavaScript evaluated in the page's current document; its value is returned (at most 1 MiB)."
                },
                "max_bytes": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": OUTPUT_MAX_BYTES,
                    "description": format!("The most bytes of the result value the answer carries (default {OUTPUT_CAP_BYTES}). Values above {OUTPUT_MAX_BYTES} are refused; through `/mcp/all` the effective page is capped at 128 KiB by the 1 MiB group mesh frame (a note says so); the evaluation itself is still refused over 1 MiB.")
                }
            },
            "required": ["target", "expression"],
            "additionalProperties": false
    })
}

fn click_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned. Optional: omit it only when exactly one page target is open for this task or holder; several pages answer target_required, none answers target_unknown."
                },
                "selector": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "CSS selector for the first element to click: 1 to 512 characters, no control characters."
                },
                "button": {
                    "type": "string",
                    "enum": ["left", "right", "middle"],
                    "default": "left",
                    "description": "Mouse button to dispatch: left (default), right or middle."
                }
            },
            "required": ["selector"],
            "additionalProperties": false
    })
}

fn type_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned. Optional: omit it only when exactly one page target is open for this task or holder; several pages answer target_required, none answers target_unknown."
                },
                "selector": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 512,
                    "description": "CSS selector for the first element to focus and type into: 1 to 512 characters, no control characters."
                },
                "text": {
                    "type": "string",
                    "maxLength": 8192,
                    "description": "The text to insert, replacing the element's selected content; at most 8192 UTF-8 bytes. May be empty, which only focuses and selects the content. Never returned or echoed."
                },
                "submit": {
                    "type": "boolean",
                    "default": false,
                    "description": "Send Enter after typing, submitting a form or triggering the page's Enter handler."
                }
            },
            "required": ["selector", "text"],
            "additionalProperties": false
    })
}

fn screenshot_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned. The result is an image content block (PNG) plus a small JSON metadata block; by default at most 512 KiB and 1280 px on the longest side."
                },
                "full": {
                    "type": "boolean",
                    "description": "Opt into the larger capture: up to 8 MiB and 4096 px on the longest side instead of the default 512 KiB / 1280 px, on the local `/mcp` door only. Through `/mcp/all` full is refused because the answer would exceed the 1 MiB group mesh frame. Defaults to false."
                },
                "format": {
                    "type": "string",
                    "enum": ["image", "json"],
                    "description": "The answer shape. image (the default) returns an MCP image content block plus a JSON metadata block (no base64 in model text); json returns the base64 PNG inside a single JSON text block for non-vision clients. Through `/mcp/all` a capture over the default cap is scaled with `next: null` and a note."
                }
            },
            "required": ["target"],
            "additionalProperties": false
    })
}

fn cast_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned. The result is the newest screencast frame as a base64 JPEG of at most 8 MiB; the stream stops itself after 60 s without a call."
                }
            },
            "required": ["target"],
            "additionalProperties": false
    })
}

fn close_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "target": {
                    "type": "string",
                    "description": "The target id browser.list or browser.open returned; the browser stays running."
                }
            },
            "required": ["target"],
            "additionalProperties": false
    })
}

fn shutdown_schema() -> Value {
    json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
    })
}
