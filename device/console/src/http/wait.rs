//! The page's own polling: how long a poll may park, and which poll answers stay silent.
//!
//! Split from `http.rs` (terminal cap): the two tools that park by design, `runs.exec` and
//! `terminal.read`, each get a bound that follows the argument the client sent plus a grace for the
//! frame and the answer. The constants mirror the device's own caps so the console never waits
//! longer than an answer can take. The same five read-only tools the page polls decide whether a
//! finished poll is the console redrawing what it already shows, which is neither an audit line nor
//! a live event.

use std::time::Duration;

use serde_json::Value;

/// How long a call that legitimately parks on the device may take, above the general `/mcp` bound.
///
/// Two tools park by design. `runs.exec` runs the command, and the console's own 30-second bound
/// would turn every run longer than that into a 504 while the command kept running and its history
/// row was still written. `terminal.read` waits `wait_ms` for output, and the device's own cap on
/// that wait is 30 seconds — exactly the console's general bound, so a legal long poll would race
/// the device's deadline and be cut by the console instead of returning its wait. In both cases the
/// bound follows the argument the client sent, plus a grace for the frame and the answer, so a
/// client sees the answer it asked to wait for. Every other tool answers in milliseconds, and
/// `None` leaves the general bound in charge.
pub(super) fn call_wait(request: &Value) -> Option<Duration> {
    let name = request
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(|name| name.as_str())?;
    let arguments = request
        .get("params")
        .and_then(|params| params.get("arguments"));
    match name {
        "runs.exec" => {
            let requested = arguments
                .and_then(|arguments| arguments.get("timeout_ms"))
                .and_then(|timeout| timeout.as_u64())
                .unwrap_or(60_000);
            let clamped = requested.clamp(1, RUNS_MAX_TIMEOUT_MS);
            // **THE CONSOLE MUST ANSWER BEFORE THE PROXY IN FRONT OF IT GIVES UP.** The operator's
            // console is reached through Cloudflare Access, whose origin timeout is about a hundred
            // seconds: a run that is proxied for ten minutes is cut there and the operator sees
            // Cloudflare's HTML error instead of this console's answer (measured 2026-10-28: two
            // `browser.eval`/`runs.exec` calls, CF 504 pages with ray ids). Ninety seconds leaves
            // room for the frame's round trip and the answer's write; a run that needs longer keeps
            // running on the device and is collected through `runs.list`.
            Some((Duration::from_millis(clamped) + RUNS_WAIT_GRACE).min(RUNS_MAX_PROXY_WAIT))
        }
        "terminal.read" => {
            // **THE DEVICE CAPS THE WAIT, SO THE CONSOLE MUST MIRROR THE CAP.** A `wait_ms` larger
            // than the device honours would otherwise make the console wait longer than any answer
            // can take; clamping keeps the console's bound tied to the wait that can actually
            // happen. Zero (or an absent/other-typed field) is not a long poll and keeps the
            // general bound.
            let requested = arguments
                .and_then(|arguments| arguments.get("wait_ms"))
                .and_then(|wait| wait.as_u64())
                .unwrap_or(0);
            let wait = requested.min(TERMINAL_MAX_WAIT_MS);
            (wait > 0).then(|| Duration::from_millis(wait) + TERMINAL_WAIT_GRACE)
        }
        _ => None,
    }
}

/// The device's own cap on `runs.exec`, mirrored so the wait cannot exceed it.
const RUNS_MAX_TIMEOUT_MS: u64 = 10 * 60 * 1000;

/// The longest a proxied call may hold the operator's HTTP request open.
pub(super) const RUNS_MAX_PROXY_WAIT: Duration = Duration::from_secs(90);

/// The round-trip grace added to a run's wait: the channel gets this much longer than the run itself.
const RUNS_WAIT_GRACE: Duration = Duration::from_secs(5);

/// The device's own cap on `terminal.read`'s `wait_ms`, mirrored so the bound cannot exceed the
/// wait the device will ever honour (device/device/src/mcp.rs clamps `wait_ms` to 30 s).
const TERMINAL_MAX_WAIT_MS: u64 = 30_000;

/// The round-trip grace added to a read's wait: the ring copy and the answer's return must fit
/// inside the channel's bound as well as the proxy's.
const TERMINAL_WAIT_GRACE: Duration = Duration::from_secs(10);

/// The proxy's backstop around a call that parks: the channel's bound plus room for the frame's
/// round trip and the answer's write.
pub(super) const WAIT_BACKSTOP_GRACE: Duration = Duration::from_secs(10);

/// Whether a tool's answer is the screen or facts the console already shows.
///
/// A poll of one of these is not a new fact about the machine: the terminal stream already draws
/// the same bytes, the Session card the same list, and the System page the same facts. The five are
/// the read-only tools the page polls; a call that a person makes with the same tool is recorded
/// because the page does not mark it `poll`. `terminal.create`, `terminal.write`, `terminal.close`
/// and every other tool stay work even when they come from the page.
fn is_poll_read(tool: Option<&str>) -> bool {
    matches!(
        tool,
        Some("terminal.read" | "terminal.screen" | "terminal.list" | "state.get" | "host.facts")
    )
}

/// Whether a finished call is the console's own successful poll of a screen it already draws.
///
/// Such an answer is neither an audit line nor a live event; a failed poll is still written as a
/// `poll` line, so the operator can find the machine's silence in the record.
pub(super) fn poll_is_silent(poll: bool, ok: bool, tool: Option<&str>) -> bool {
    poll && ok && is_poll_read(tool)
}
