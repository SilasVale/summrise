//! `terminal`: the declaration. The implementation lives in `device/src/capabilities/terminal.rs`.

use serde_json::{json, Value};

use crate::capabilities::{OUTPUT_CAP_BYTES, OUTPUT_MAX_BYTES};
use crate::registry::{Capability, ToolDef};
use crate::session::GOAL_MAX_CHARS;
/// The largest row or column count a session accepts.
pub const MAX_DIMENSION: u16 = 1000;
/// The most trailing lines `terminal.screen` returns.
pub const MAX_SCREEN_LINES: usize = 1000;
/// Serial framing defaults: 115200 8N1.
pub const DEFAULT_BAUD: u32 = 115_200;
pub const DEFAULT_DATA_BITS: u8 = 8;
pub const DEFAULT_STOP_BITS: u8 = 1;
/// Terminal defaults for a session that names no size.
pub const DEFAULT_ROWS: u16 = 24;
pub const DEFAULT_COLS: u16 = 80;
/// How many trailing lines `terminal.screen` returns when the caller names no count.
pub const DEFAULT_SCREEN_LINES: usize = 60;

/// The manual entry, rendered into the guide beside the tool list.
pub const GUIDE: &str = "The terminal capability runs a session and moves bytes through it. terminal.create starts one: a local shell (pty), an SSH shell whose host key is pinned on first use (ssh), or an OS serial port named by the caller (serial, never enumerated). A Linux/macOS pty defaults to bash; a Windows pty starts only the shell named by the caller or by the device's SUMMRISE_TERMINAL_SHELL and refuses with terminal_shell_required when neither is set. The id it returns is what every other terminal tool names. terminal.create may carry a goal: one sentence saying what the session is for, authored by the caller. terminal.goal sets or clears that sentence on a live session (the session's creator or an Owner door may write it), terminal.write sends UTF-8 text to the session; terminal.read returns output after a cursor and the next cursor, optionally parking up to 30 s for new output and optionally paging the retained tail. terminal.resize only reshapes the window (a serial session has none), terminal.screen returns the tail as a person would see it without moving the cursor, terminal.list names the live sessions with their holder and goal, and terminal.close ends one and never reuses its id. At most 16 sessions are live, each retains 1 MiB of output, and a session idle for 30 minutes is closed.";

/// This capability's declaration: the one place its tools and their schemas are written down.
pub const CAPABILITY: Capability = Capability {
    name: "terminal",
    guide: GUIDE,
    tools: &[
        ToolDef {
            name: "terminal.create",
            destructive: true,
            description: "Use when you need an interactive shell on this machine or a remote host (PTY, SSH or serial).\n\nStart a session of the requested kind; kind pty runs a local shell on a new pseudo-terminal (Linux/macOS default to bash; Windows starts only a program named by shell or by the device's SUMMRISE_TERMINAL_SHELL, and refuses with terminal_shell_required when neither is set), kind ssh opens a remote shell whose host key is pinned on first use and refused if it changes, and kind serial opens the OS port path named by port (for example COM3 or /dev/ttyUSB0) at 115200 8N1 unless baud, parity, data_bits and stop_bits say otherwise. A serial port is never enumerated or guessed. An optional goal is one sentence saying what the session is for; it is recorded with the caller as its author. At most 16 sessions may be live, each retains 1 MiB of output, and a session idle for 30 minutes is closed.",
            schema: Some(create_schema),
        },
        ToolDef {
            name: "terminal.write",
            destructive: true,
            description: "Use when you need to type a command or send input to a live terminal session.\n\nWrite UTF-8 text to a live session's input: a pty or ssh shell runs it as a command, and a serial session sends the bytes on the port. At most 1 MiB per call, and a write that cannot finish in 5 seconds is refused.",
            schema: Some(write_schema),
        },
        ToolDef {
            name: "terminal.read",
            destructive: false,
            description: "Use when you need more output from a live terminal session after terminal.write or terminal.screen.\n\nRead a session's output since a cursor and return the new cursor; only the newest 1 MiB is retained, so an older cursor is refused. Optional wait_ms (0-30000) parks until output arrives or the deadline passes; a terminal client should use it instead of polling. Optional limit pages the retained tail: at most that many bytes, oldest first, and the returned cursor advances by what the page carried. Without a limit the answer carries at most 64 KiB by default and a cut page is marked truncated with next_cursor and next hints; a default text cut lands on a UTF-8 character boundary, and the next page starts there. An explicit limit can ask for up to 1 MiB; through `/mcp/all` the page is capped at 96 KiB by the 1 MiB group mesh frame (a note says so).",
            schema: Some(read_schema),
        },
        ToolDef {
            name: "terminal.resize",
            destructive: false,
            description: "Use when a live terminal session's window size needs to match the screen or layout.\n\nResize a live session; a local shell receives SIGWINCH and a remote shell a window-change request. A serial session has no window, so resizing it is a successful no-op. Rows and columns are 1..=1000.",
            schema: Some(resize_schema),
        },
        ToolDef {
            name: "terminal.close",
            destructive: false,
            description: "Use when a terminal session is no longer needed and its shell or connection should end.\n\nClose a session and end its shell, SSH connection or serial handle; the id is never reused.",
            schema: Some(close_schema),
        },
        ToolDef {
            name: "terminal.list",
            destructive: false,
            description: "Use when you need to see which terminal sessions are live and who opened them.\n\nList the live sessions with their kind, start time, the door that opened each, and the goal it carries.",
            schema: Some(list_schema),
        },
        ToolDef {
            name: "terminal.goal",
            destructive: false,
            description: "Use when the purpose of a live terminal session changes or should be cleared.\n\nSet or clear a live session's goal: one sentence saying what the session is for, authored by the caller. action set needs goal (1..=200 characters after trimming, one line, no control characters); action clear removes it and takes no goal. Only the session's creator or an Owner door (the install door, the panel) may write it; anyone else is refused and the goal is unchanged.",
            schema: Some(goal_schema),
        },
        ToolDef {
            name: "terminal.screen",
            destructive: false,
            description: "Use when you want the current screen tail of a live terminal session as a person would see it.\n\nRead the tail of a session's output as a person would see it — escape sequences removed, the last N lines — without moving the read cursor.",
            schema: Some(screen_schema),
        },
    ],
};

fn create_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": ["pty", "ssh", "serial"],
                    "description": "The kind of session to start. pty runs a local shell on a new pseudo-terminal; ssh opens a remote shell whose host key is pinned on first use; serial opens the OS port path the caller names at 115200 8N1 unless framing is given."
                },
                "shell": {
                    "type": "string",
                    "description": "For kind pty: the program to run. On Linux/macOS the default is bash. Windows never picks a shell implicitly: pass the program here or set SUMMRISE_TERMINAL_SHELL on the device; with neither, terminal.create is refused with terminal_shell_required. This is one program path, not a command line with arguments."
                },
                "host": {
                    "type": "string",
                    "description": "For kind ssh: the server's DNS name or IP address."
                },
                "port": {
                    "oneOf": [
                        {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 65535,
                            "description": "For kind ssh: the server's TCP port."
                        },
                        {
                            "type": "string",
                            "minLength": 1,
                            "description": "For kind serial: the OS port path, e.g. COM3 on Windows or /dev/ttyUSB0 on Unix. The capability never enumerates or guesses a port."
                        }
                    ]
                },
                "user": {
                    "type": "string",
                    "description": "For kind ssh: the remote user whose shell runs."
                },
                "auth": {
                    "type": "object",
                    "properties": {
                        "kind": {
                            "type": "string",
                            "enum": ["password", "key"],
                            "description": "password sends a password; key presents an OpenSSH private key."
                        },
                        "password": {
                            "type": "string",
                            "description": "For kind password: the password. Never logged."
                        },
                        "path": {
                            "type": "string",
                            "description": "For kind key: an absolute path to an OpenSSH private key. Never logged; an unreadable or relative path is refused."
                        }
                    },
                    "required": ["kind"],
                    "additionalProperties": false
                },
                "host_key": {
                    "type": "string",
                    "description": "For kind ssh: the SHA-256 fingerprint the server's key must match, e.g. SHA256:... . When given, no trust-on-first-use is performed, and a mismatch is refused before authentication."
                },
                "baud": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": u32::MAX,
                    "description": format!("For kind serial: bits per second (default {}). A rate the port rejects is an error, not a fallback.", DEFAULT_BAUD)
                },
                "parity": {
                    "type": "string",
                    "enum": ["none", "odd", "even"],
                    "description": "For kind serial: the parity mode (default none)."
                },
                "data_bits": {
                    "type": "integer",
                    "enum": [5, 6, 7, 8],
                    "description": format!("For kind serial: data bits per character (default {}).", DEFAULT_DATA_BITS)
                },
                "stop_bits": {
                    "type": "integer",
                    "enum": [1, 2],
                    "description": format!("For kind serial: stop bits per character (default {}).", DEFAULT_STOP_BITS)
                },
                "rows": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": format!("Terminal rows (default {DEFAULT_ROWS}).")
                },
                "cols": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": format!("Terminal columns (default {DEFAULT_COLS}).")
                },
                "goal": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": GOAL_MAX_CHARS,
                    "description": format!("One sentence saying what the session is for: 1..={GOAL_MAX_CHARS} characters after trimming, one line, no control characters. It is recorded with the caller as its author.")
                }
            },
            "required": ["kind"],
            "additionalProperties": false
    })
}

fn write_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id terminal.create returned."
                },
                "data": {
                    "type": "string",
                    "description": "UTF-8 text for the session's input; write \"\\n\" to run a command. At most 1 MiB per call, and a write that cannot finish in 5 seconds is refused."
                }
            },
            "required": ["id", "data"],
            "additionalProperties": false
    })
}

fn read_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id terminal.create returned."
                },
                "cursor": {
                    "type": "integer",
                    "minimum": 0,
                    "description": "Read output after this cursor. 0 (the default) reads all retained output; the returned cursor is the next call's value."
                },
                "wait_ms": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": 30000,
                    "description": "Wait up to this long for new output when the cursor is already at the end; absent/0 answers immediately. The device caps the wait at 30 s."
                },
                "limit": {
                    "type": "integer",
                    "minimum": 1,
                    "description": format!("Return at most this many bytes from the cursor, oldest first; the returned cursor advances by what the page carried, so the next call continues. Absent returns a page of at most {OUTPUT_CAP_BYTES} bytes with truncated/next hints (the cut backs up to a UTF-8 boundary for text output); values above {OUTPUT_MAX_BYTES} are clamped to that ceiling, and through `/mcp/all` to 96 KiB by the 1 MiB group mesh frame.")
                }
            },
            "required": ["id"],
            "additionalProperties": false
    })
}

fn resize_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id terminal.create returned."
                },
                "rows": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": "The new row count."
                },
                "cols": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_DIMENSION,
                    "description": "The new column count."
                }
            },
            "required": ["id", "rows", "cols"],
            "additionalProperties": false
    })
}

fn close_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id terminal.create returned. Its shell is killed and the id is not reused."
                }
            },
            "required": ["id"],
            "additionalProperties": false
    })
}

fn list_schema() -> Value {
    json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
    })
}

fn goal_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id terminal.create returned."
                },
                "action": {
                    "type": "string",
                    "enum": ["set", "clear"],
                    "description": "set writes the goal; clear removes it and takes no goal."
                },
                "goal": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": GOAL_MAX_CHARS,
                    "description": format!("For action set: one sentence, 1..={GOAL_MAX_CHARS} characters after trimming, one line, no control characters.")
                }
            },
            "required": ["id", "action"],
            "additionalProperties": false
    })
}

fn screen_schema() -> Value {
    json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "A session id from terminal.create or terminal.list."
                },
                "lines": {
                    "type": "integer",
                    "minimum": 0,
                    "maximum": MAX_SCREEN_LINES,
                    "description": format!("How many trailing lines to return (default {DEFAULT_SCREEN_LINES}).")
                }
            },
            "required": ["id"],
            "additionalProperties": false
    })
}
