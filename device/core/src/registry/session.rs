//! Which argument names a call's session: the capability that owns sessions and the schema
//! reading that decides it.
//!
//! Split from `registry.rs` (third cut). `super::*` brings the parent imports and the table.

use super::*;

/// The capability whose tools act on a session: a PTY, SSH or serial session is a session, and no
/// other capability's `id` is one (`monitor.probe`'s id is a target, `system.process_kill`'s a pid).
pub(crate) const SESSION_CAPABILITY: &str = "terminal";

/// The argument a session tool names its session with.
const SESSION_ARG: &str = "id";

/// The argument a call names its session with, or `None` when it names no session.
///
/// The gate's only way to find the session a call acts on: inheritance is resolved from this map,
/// never by a renderer parsing arguments. A tool names a session only when **both** facts hold —
/// it belongs to the capability that owns sessions ([`SESSION_CAPABILITY`]) and its own declared
/// schema has an `id` argument. Both are read from the registry, so nothing is guessed from a name:
/// `terminal.create` makes the session and declares no `id`; `terminal.list` takes no arguments at
/// all; a `terminal.<something>` that is not declared is not a tool and names nothing. `txn.begin`
/// names the session it binds to as `session`. Everything else is device-scope or must pass `txn`
/// explicitly.
pub fn session_arg(name: &str) -> Option<&'static str> {
    if name == "txn.begin" {
        return Some("session");
    }
    let (capability, declaration) = CAPABILITIES.iter().find_map(|capability| {
        let declaration = capability
            .tools
            .iter()
            .find(|declared| declared.name == name)?;
        Some((capability, declaration))
    })?;
    if capability.name != SESSION_CAPABILITY {
        return None;
    }
    let schema = declaration.schema?;
    let schema = schema();
    let properties = schema.get("properties")?.as_object()?;
    properties.contains_key(SESSION_ARG).then_some(SESSION_ARG)
}
