//! The configured ports: the one piece of state this crate owns.
//!
//! The predicates in the crate root are pure functions of a URL and of these
//! three thread-local values — the agent's port, the DSH port and the extra
//! DSH doors. Keeping the state in its own module is the same boundary the
//! sibling `summrise-shell-policy` crate draws with its `boot` module: state
//! and its accessors on one side, the decisions that read them on the other.
//! The thread-local (rather than process-wide) shape is the crate root's to
//! explain; this module only holds the values and the rules for setting them.
//! The Electron tree ships the committed wasm/glue built from this crate and
//! pins the loaded surface (`device/desktop-electron/test/url-policy-wasm.test.mjs`);
//! `cargo test -p summrise-url-policy` is the decisions' Rust-side record.

use std::cell::{Cell, RefCell};

use url::Url;

/// The agent's canonical port (the TypeScript's `18080`), used whenever none was configured.
pub const DEFAULT_AGENT_PORT: u16 = 18080;
/// The DSH component's default port (the TypeScript's `18081`).
pub const DEFAULT_DSH_PORT: u16 = 18081;

/// The port range every setter applies: `Number.isInteger(port) && port > 0 && port < 65536`, on an
/// `f64` because that is what JavaScript passes. `Number.isInteger` is NOT "a number": it is finite,
/// integral, and not NaN — and an integral `f64` is what a wasm `f64` parameter must be re-checked
/// for, since a non-integral value would otherwise be silently truncated at the boundary.
pub(crate) fn valid_port(port: f64) -> Option<u16> {
    if port.is_finite() && port.fract() == 0.0 && port > 0.0 && port < 65536.0 {
        Some(port as u16)
    } else {
        None
    }
}

thread_local! {
    /// The configured agent port; `None` is the TypeScript's `null` ("follow the default").
    static AGENT_PORT: Cell<Option<u16>> = const { Cell::new(None) };
    /// The configured DSH port; `None` is the default.
    static DSH_PORT: Cell<Option<u16>> = const { Cell::new(None) };
    /// The extra DSH doors, in the order they were added — a `Vec` and not a `BTreeSet`, because the
    /// TypeScript's `Set<number>` is INSERTION-ordered and `dshOrigins()` reports that order.
    static EXTRA_DSH_PORTS: RefCell<Vec<u16>> = const { RefCell::new(Vec::new()) };
}

/// `setAgentPort`: an invalid port is IGNORED, never a panic and never a reset to the default. The
/// shell calls this once at boot with an environment value, a `config.yaml` value or `18080`, and a
/// predicate that ran before it would otherwise be pinned to a port nothing is listening on.
pub fn set_agent_port(port: f64) {
    if let Some(p) = valid_port(port) {
        AGENT_PORT.with(|c| c.set(Some(p)));
    }
}

/// `getAgentPort`.
pub fn get_agent_port() -> u16 {
    AGENT_PORT.with(|c| c.get()).unwrap_or(DEFAULT_AGENT_PORT)
}

/// `agentBase` — the origin the shell probes and loads, as a string.
pub fn agent_base() -> String {
    format!("http://127.0.0.1:{}", get_agent_port())
}

/// `new URL(agentBase()).origin`, through the parser rather than by formatting.
///
/// THIS IS NOT THE SAME STRING AS `agent_base()`, and the difference is the reason it is computed
/// this way: for a port of 80 the WHATWG serializer ELIDES the port, so the origin of
/// `http://127.0.0.1:80` is `http://127.0.0.1`. The TypeScript compared `new URL(url).origin` against
/// `new URL(agentBase()).origin`, so a configured port of 80 matched `http://127.0.0.1/` and not
/// `http://127.0.0.1:80/`; formatting the string here would have inverted that without a test.
pub(crate) fn agent_origin() -> String {
    Url::parse(&agent_base())
        .expect("agentBase() builds a URL this module owns")
        .origin()
        .ascii_serialization()
}

/// `setDshPort`. The DSH's port is deliberately NOT the agent's: the agent's origin is where the panel
/// lives, and a view that could load the panel could also load `/api/*` with the panel's authority.
pub fn set_dsh_port(port: f64) {
    if let Some(p) = valid_port(port) {
        DSH_PORT.with(|c| c.set(Some(p)));
    }
}

/// `getDshPort`.
pub fn get_dsh_port() -> u16 {
    DSH_PORT.with(|c| c.get()).unwrap_or(DEFAULT_DSH_PORT)
}

/// `dshBase` — the primary door, as a string. NOT parsed, exactly as the TypeScript's was: see
/// `is_dsh_url` for the difference that makes.
pub fn dsh_base() -> String {
    format!("http://127.0.0.1:{}", get_dsh_port())
}

/// `addDshPort` — admit ONE host's forward as a door.
///
/// The range check is a REFUSAL THE CALLER CAN PRINT rather than a silent skip: the agent owns the
/// list (`/api/workspace/harnesses`) and the shell admits what the answer names, so a port the shell
/// cannot use must be visible rather than swallowed. The message is the TypeScript's.
pub fn add_dsh_port(port: f64) -> Result<(), String> {
    match valid_port(port) {
        Some(p) => {
            EXTRA_DSH_PORTS.with(|ports| {
                let mut ports = ports.borrow_mut();
                if !ports.contains(&p) {
                    ports.push(p);
                }
            });
            Ok(())
        }
        None => Err(format!("not a port: {port}")),
    }
}

/// `clearExtraDshPorts` — the list is not append-only: a host that was dropped stops being a door.
pub fn clear_extra_dsh_ports() {
    EXTRA_DSH_PORTS.with(|ports| ports.borrow_mut().clear());
}

/// `dshOrigins` — every origin the harness view may load, the primary door first.
///
/// The TypeScript built a `Set` seeded with the primary port and mapped it to RAW origin strings. This
/// keeps both properties: the primary port is first, insertion order follows, and the strings are not
/// run back through the parser — so a DSH port of 80 yields `http://127.0.0.1:80`, which no parsed
/// origin will ever equal. That asymmetry is the original behaviour, not a bug to fix here.
pub fn dsh_origins() -> Vec<String> {
    let mut ports = vec![get_dsh_port()];
    EXTRA_DSH_PORTS.with(|extra| {
        for port in extra.borrow().iter() {
            if !ports.contains(port) {
                ports.push(*port);
            }
        }
    });
    ports
        .into_iter()
        .map(|port| format!("http://127.0.0.1:{port}"))
        .collect()
}
