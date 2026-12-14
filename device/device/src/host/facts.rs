//! The device's fact documents: the host facts, the capability it advertises and the channel
//! frame that carries them.
//!
//! Split from `host.rs` (first cut). `super::*` brings the parent imports and the update story.

use super::*;

/// The machine facts, as the wire sees them.
pub fn facts(data: &std::path::Path) -> serde_json::Value {
    let mut document = platform_facts();
    // This app's own boots, newest first: the half of "why did it restart" the launcher does not
    // keep. An unreadable journal contributes an empty list rather than failing the facts.
    document["restarts"] =
        serde_json::json!(crate::restarts::recent(data, crate::restarts::IN_FACTS)
            .into_iter()
            .map(|entry| serde_json::json!({
                "at_ms": entry.at_ms,
                "version": entry.version,
                "channel": entry.channel,
                "pid": entry.pid,
            }))
            .collect::<Vec<_>>());
    if let Some(helper) = crate::helper::current() {
        let pid = helper.pid();
        let registered = helper.port().is_some();
        let session = pid.and_then(session_of_process);
        document["helper"] = serde_json::json!({
            "registered": registered,
            "pid": pid,
            "session": session,
        });
    } else {
        document["helper"] = serde_json::json!({ "registered": false });
    }
    // The five-minute repair task's health, from the machine's own Task Scheduler: registered, its
    // last run and result, and its next run. Absent when the machine could not answer; the console
    // draws no row rather than reading an unread answer as a healthy task.
    if let Some(task) = crate::repair_task::facts() {
        document["repair_task"] = task;
    }
    /* **THE INSTALL ROOT IS NOT THE EXECUTABLE'S DIRECTORY ON A VERSIONED INSTALL (measured 2026-11-10).**
    Every machine this product ships runs `<install>/versions/<name>/summrise-device.exe`, so
    `current_exe().parent()` is `…/versions/0.3.292` — and the four facts that join the install root
    (`summrise-shell.exe`, `baseline/`, `swap.result.json`) all came back absent on a machine where
    every one of them exists. Measured on DESKTOP-9VH92BJ: `C:\Program Files\Summrise\summrise-shell.exe`
    is there (1,514,496 bytes) while `/api/host` said `shell.present: false`, and that false fact is
    what makes "is the tray installed?" unanswerable from the console. `updater::install_root_of`
    already makes that decision (the launcher's `--stage` mode uses it); the facts were the one caller
    still reading the raw directory. */
    let install = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(install_root_of_dir));
    // What this build can do beyond request/answer. The console offers a terminal stream only to
    // a device that names this capability: an older build would fail to parse the subscribe frame
    // and answer nothing at all, which is a hung stream rather than a fallback.
    document["caps"] = serde_json::json!([CAP_TERMINAL_STREAM]);
    document["update"] = match install.as_deref() {
        Some(install) => update_state(install),
        None => serde_json::json!({
            "current": null,
            "previous": null,
            "pending": null,
            "last_swap": null,
            "repairs": [],
        }),
    };
    // The tray half's file, as this install has it. The canary update does NOT carry the shell, so
    // its digest is the one fact that tells an operator whether the icon on the machine is the build
    // they think it is; without it, "the tray is old" is indistinguishable from "the tray is right"
    // until someone reports a missing menu entry.
    document["shell"] = match install.as_deref() {
        Some(install) => shell_state(install),
        None => serde_json::json!({ "present": false }),
    };
    document
}

/// The install root the FACTS read, from the directory the running executable was started in.
///
/// **A VERSIONED INSTALL'S EXECUTABLE IS ONE LEVEL BELOW ITS ROOT** (measured 2026-11-10): every machine
/// this product ships runs `<install>/versions/<name>/summrise-device.exe`, so the executable's own
/// directory is the VERSION directory and the shell file, the baseline generations and the swap result
/// all sit one level above it. `updater::install_root_of` already makes that decision for the launcher's
/// hidden modes; this is the same rule at the seam the facts read, so a test can point at it without
/// asking the process where it is.
pub(crate) fn install_root_of_dir(dir: &Path) -> PathBuf {
    crate::updater::install_root_of(dir)
}

/// The installed `summrise-shell.exe`'s digest and size, for the console to show beside the app's own
/// release facts. Absent on a machine whose tray was never installed.
pub(crate) fn shell_state(install: &Path) -> serde_json::Value {
    let path = install.join("summrise-shell.exe");
    let Ok(bytes) = std::fs::read(&path) else {
        return serde_json::json!({ "present": false });
    };
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&bytes);
    serde_json::json!({
        "present": true,
        "sha256": digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        "bytes": bytes.len(),
    })
}

/// The capability a device advertises when its channel can stream a terminal's output.
pub const CAP_TERMINAL_STREAM: &str = "terminal.stream";

/// The frame the device sends on its channel: the console reads `host` and stores it per device, and
/// reads the top-level `update` as the device's own account of its last start.
///
/// The `update` key is omitted when `<data>/state.json` is missing or unreadable. A section with
/// `null` fields would be a claim where the device has no fact, and the console is told to draw
/// nothing new for a device that sent nothing.
pub fn frame(data: &std::path::Path) -> String {
    frame_with_channel_gap(data, None)
}

/// [`frame`] with the device's measured channel gap on the first frame after a reconnect.
///
/// `channel_gap_ms` is an additive, optional top-level `u64` in milliseconds. It is derived at read
/// time from the device's own channel-liveness observation — never read from or written to storage —
/// and is spent on the first frame after a loss: a zero or missing gap leaves the frame exactly as an
/// older device sent it, so an old console ignores a key it never knew and a new console invents
/// nothing.
pub fn frame_with_channel_gap(data: &std::path::Path, channel_gap_ms: Option<u64>) -> String {
    let mut frame = serde_json::json!({ "host": facts(data) });
    if let Some(update) = update_story(data) {
        frame["update"] = update;
    }
    if let Some(gap_ms) = channel_gap_ms.filter(|gap| *gap > 0) {
        frame["channel_gap_ms"] = serde_json::json!(gap_ms);
    }
    // The services this device offers, as one additive section. An old console ignores a member it
    // does not know, and an old device sends none, so the frame stays readable both ways. It repeats
    // with every report on purpose: a registration is a claim about the channel that is live now,
    // and repeating it is what lets a console that missed one still converge.
    frame["services"] = serde_json::to_value(crate::node::registration())
        .expect("a registration of valid names serializes");
    frame.to_string()
}

/// Convert the device's monotonic channel-loss duration into the wire's millisecond `u64`.
///
/// `Instant::elapsed` cannot be negative; a duration beyond `u64::MAX` milliseconds saturates
/// instead of wrapping into a small, believable gap.
pub(crate) fn gap_ms_saturating(elapsed: std::time::Duration) -> u64 {
    elapsed.as_millis().try_into().unwrap_or(u64::MAX)
}
