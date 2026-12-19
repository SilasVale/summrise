//! `screen`: the declaration. The implementation lives in `device/src/capabilities/screen.rs`.

use serde_json::{json, Value};

use crate::registry::{Capability, ToolDef};

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = "The screen capability reads the logged-in user's desktop through the per-user helper. It is the only capability that runs in that session: the service cannot see a desktop it does not own, so the helper takes the picture and the device refuses with a sentence when no helper is running, the session is locked or disconnected, or the helper did not register this boot. A desktop nobody is looking at is not a picture.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "screen",
    guide: GUIDE,
    tools: &[ToolDef {
        name: "screen.capture",
        destructive: false,
        description: "Capture the logged-in user's screen as a PNG image content block through the per-user helper, plus a small JSON metadata block with mime, bytes and dimensions; the default AI-facing image is capped at 512 KiB and 1280 px on the longest side (inside the 1 MiB group mesh frame), `full: true` allows up to 8 MiB and 4096 px on the local `/mcp` door only — through `/mcp/all` it is refused, and a scaled default carries `next: null` with a note — and `format: \"json\"` returns the base64 PNG as a JSON text block for non-vision clients. A session that is locked, disconnected, or has no helper running is refused with a sentence; a desktop nobody is looking at is not a picture.",
        schema: Some(capture_schema),
    }],
};

fn capture_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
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
        "additionalProperties": false
    })
}
