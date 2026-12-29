//! `files`: the declaration. The implementation lives in `device/src/capabilities/files.rs`.

use serde_json::{json, Value};

use crate::capabilities::{OUTPUT_CAP_BYTES, OUTPUT_MAX_BYTES};
use crate::registry::{Capability, ToolDef};

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = "\
The files capability works inside the device's files roots. Every path is relative to `workspace` \
(the default) or `shared` (only when the operator configured it); an absolute path, a `..` \
component, or a symlink that resolves outside the root is refused. `files.write` does not create \
missing parents: make one with `files.mkdir`. A read returns at most 1 MiB; ask for \
`encoding: \"base64\"` when the file is not text. A file larger than 1 MiB is refused rather than \
paged. A read page defaults to 64 KiB; pass `cursor` (a raw byte offset) and `max_bytes` (at most \
1 MiB) to page through a file up to 1 MiB. Through `/mcp/all` the answer rides one 1 MiB mesh \
frame, so a page is capped lower (128 KiB of text or 640 KiB of base64, noted in the metadata) \
and the `next` hint always asks for a reachable page. A directory with more than 1000 entries is \
refused rather than truncated; pass `offset` to list it one page of at most 1000 entries at a \
time.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "files",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "files.read",
            destructive: false,
            description: concat!(
                "Use when you need the contents of a file inside the device's files root (source, logs, configs).\n\nRead a file inside one of this machine's files roots: workspace by default, or shared when the operator configured it (the optional root argument). ",
                "The answer is one page of at most 64 KiB by default; pass `cursor` (raw byte offset) and `max_bytes` (at most 1 MiB) to retrieve more of a file up to 1 MiB, and a truncated page carries a small JSON metadata block with `truncated`, `cursor`, `next_cursor` and `next`. A file larger than 1 MiB is refused, not paged. Through `/mcp/all` pages are capped lower (128 KiB text / 640 KiB base64) and a note says so; `next` stays reachable."
            ),
            schema: Some(read_schema),
        },
        ToolDef {
            name: "files.write",
            destructive: true,
            description: "Use when you need to create or replace a file inside the device's files root.\n\nWrite a file inside one of this machine's files roots; its parent must exist. Pass root: \"shared\" to use the operator-configured second root.",
            schema: Some(write_schema),
        },
        ToolDef {
            name: "files.mkdir",
            destructive: false,
            description: "Use when you need a new directory inside the device's files root before writing files.\n\nCreate one directory inside one of this machine's files roots; never overwrites. Pass root: \"shared\" to use the operator-configured second root.",
            schema: Some(mkdir_schema),
        },
        ToolDef {
            name: "files.list",
            destructive: false,
            description: "Use when you need to see the entries of a directory inside the device's files root.\n\nList a directory inside one of this machine's files roots, sorted by name. Without `offset`, the answer is an array of at most 1000 entries; a larger directory is refused — pass `offset` to page through it. With `offset`, the answer is `{entries, offset, total, next_offset}` with at most 1000 entries from that zero-based position; `next_offset` is null at the end. Pass root: \"shared\" to use the operator-configured second root.",
            schema: Some(list_schema),
        },
    ],
};

fn read_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "A path relative to the device's files root, e.g. notes/todo.txt."
            },
            "root": {
                "type": "string",
                "enum": ["workspace", "shared"],
                "description": "Which configured root the path is relative to. workspace is the default; shared exists only when the operator configured it."
            },
            "encoding": {
                "type": "string",
                "enum": ["utf8", "base64"],
                "description": "How to return the bytes. utf8 (the default) is the file's text and fails on a file that is not text; base64 returns the bytes encoded, for a file that is not text."
            },
            "cursor": {
                "type": "integer",
                "minimum": 0,
                "description": "Raw byte offset to start this page at; defaults to 0. A truncated page's metadata block names the next offset in `next_cursor`."
            },
            "max_bytes": {
                "type": "integer",
                "minimum": 1,
                "maximum": OUTPUT_MAX_BYTES,
                "description": format!("The most output bytes this page returns (default {OUTPUT_CAP_BYTES}); for base64, the encoded string stays within this many bytes. Values above {OUTPUT_MAX_BYTES} are refused.")
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

fn write_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "A path relative to the device's files root; its parent must exist (create it with files.mkdir)."
            },
            "root": {
                "type": "string",
                "enum": ["workspace", "shared"],
                "description": "Which configured root the path is relative to. workspace is the default; shared exists only when the operator configured it."
            },
            "content": {
                "type": "string",
                "description": "The bytes to write, at most 1 MiB, encoded as the `encoding` says. It replaces the file's bytes."
            },
            "encoding": {
                "type": "string",
                "enum": ["utf8", "base64"],
                "description": "How `content` encodes the bytes: utf8 (the default) for text, base64 for anything else. The 1 MiB limit applies to the decoded bytes."
            }
        },
        "required": ["path", "content"],
        "additionalProperties": false
    })
}

fn mkdir_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "One directory relative to the files root, e.g. notes; its parent must exist. It never overwrites or deletes."
            },
            "root": {
                "type": "string",
                "enum": ["workspace", "shared"],
                "description": "Which configured root the path is relative to. workspace is the default; shared exists only when the operator configured it."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "A directory relative to the files root; \"\" lists the root. Returns at most 1000 entries per page, sorted; without offset a larger directory is an error."
            },
            "root": {
                "type": "string",
                "enum": ["workspace", "shared"],
                "description": "Which configured root the path is relative to. workspace is the default; shared exists only when the operator configured it."
            },
            "offset": {
                "type": "integer",
                "minimum": 0,
                "description": "Return one page of at most 1000 entries starting at this zero-based position, as {entries, offset, total, next_offset}. Omit it for the array answer (a directory over 1000 entries is refused)."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}
