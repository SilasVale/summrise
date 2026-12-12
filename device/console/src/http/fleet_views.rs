//! The fleet listing views (`GET /fleet`): one row per device with its presence, its retry hint,
//! today's day counts, its last outages and its channel activity.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler body and the shapes it serialises. Its reach into
//! the parent is the shared seams every operator route uses: `AppState`, the `OperatorSession`
//! gate, the audit window vocabulary and the mutex helper.

use super::*;

/// One pass over the audit's newest lines, shared by every row: the file is read once per fleet
/// call, and the boundary maps and day counts are built after the read returns, so the writer is not
/// held while the answer is serialised.
async fn device_views(app: &AppState) -> Vec<DeviceView> {
    let window = app.audit.fleet_window().await;
    let last_outages = last_outages_with_claims(&window.boundaries.last_outages, app);
    // `today` is the day read, not the window read: the newest 2,000 lines are still the absence
    // read and the timeline's window, but a count that shrinks while the day runs is not a day.
    let day = app.audit.day((app.now)()).await;
    let workspace = app.principal().workspace;
    let workspace_epoch = app.workspace().grant_epoch;
    // One presence read for the whole answer: a row's online state, services and moments come
    // from the authority's view, never from a second walk of the live channel map.
    let presence = app
        .channels
        .presence_view(&workspace)
        .with_last_lefts(&window.boundaries.last_lefts);
    if presence.truncated {
        eprintln!(
            "summrise-console: presence view truncated at {MAX_PRESENCE_ROWS} rows; the fleet answer is incomplete"
        );
    }
    lock(&app.devices)
        .list_for(&workspace)
        .into_iter()
        .map(|device| {
            // One row read per device: every presence-derived member below is that row's, never a
            // second walk of the authority.
            let row = presence.row(&device.id);
            // The applied epoch is the delivery ledger's, not the presence row's: the row's copy
            // is rebuilt on reconnect while the ledger remembers the last ack.
            let epoch = app.channels.applied_epoch(&device.id);
            let epoch_confirmed_at_ms = row.and_then(|row| row.epoch_confirmed_at_ms);
            // The ledger owes a capable device the workspace's epoch until it reports applying
            // it (or a newer one); a device that never advertised control state is never sent one.
            let control_pending = app.channels.supports_control(&device.id)
                && epoch.is_none_or(|applied| applied < workspace_epoch);
            DeviceView {
                online: row.is_some_and(|row| row.online),
                services: row
                    .map(|row| {
                        row.services
                            .iter()
                            .map(|name| name.as_str().to_owned())
                            .collect()
                    })
                    .unwrap_or_default(),
                // The live channel wins; the registry's last announced version is the offline answer.
                version: app
                    .channels
                    .version(&device.id)
                    .or_else(|| device.last_version.clone()),
                host: app.channels.host(&device.id),
                update: app.channels.update(&device.id),
                last_attempt: app.channels.retry(&device.id).map(|note| RetryView {
                    attempts: note.attempts,
                    reason: note.reason,
                }),
                today: day_view(day.devices.get(&device.id), day.since_ms, day.bounded),
                last_outage: outage_view(last_outages.get(&device.id).copied()),
                // The view owns a known device's silence start; for one it does not know (a registry
                // restarted since the channel last left) the audit's durable pair is the only evidence.
                last_left_ms: row
                    .and_then(|row| row.last_left_ms)
                    .or_else(|| window.boundaries.last_lefts.get(&device.id).copied()),
                channel_activity: channel_activity_view(
                    window.boundaries.activity.get(&device.id).copied(),
                    window.read,
                ),
                last_frame_ms: row.and_then(|row| row.last_frame_ms),
                // The applied epoch is the ledger's; the confirmation moment is the presence
                // row's, and stays absent until something records one.
                epoch,
                epoch_confirmed_at_ms,
                control_pending,
                // A name given at registration wins; the machine's own name is a fallback for the
                // devices that never gave one, which is all of them so far.
                name: device.name.or_else(|| app.channels.name(&device.id)),
                id: device.id,
                public_key: device.public_key,
                registered_at_ms: device.registered_at_ms,
                last_seen_ms: device.last_seen_ms,
            }
        })
        .collect()
}

pub(super) async fn list_devices(State(app): State<AppState>, _: OperatorSession) -> Json<Vec<DeviceView>> {
    Json(device_views(&app).await)
}

/// A registered device as the operator's list sees it: the registry's facts plus the channel's.
#[derive(serde::Serialize)]
pub(super) struct RetryView {
    pub(super) attempts: u8,
    pub(super) reason: String,
}

/// One machine's day as `/fleet` serves it: the AI's calls in the local calendar day, how many of
/// them failed, and where the day's coverage starts when the file cannot prove all of it.
#[derive(serde::Serialize)]
pub(super) struct DayView {
    client_calls: u64,
    failed: u64,
    /// The local time the read's coverage starts at, when a rotation (or the scan bound) means the
    /// file does not hold the whole day. Omitted for a whole day.
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    /// The scan hit its line bound before midnight: the numbers are the newest lines only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    /// The line bound, when it was hit. The page states how many lines the count covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
}

/// The day of one machine, or `None` when today's read names it nowhere.
pub(super) fn day_view(
    day: Option<&crate::audit::DayBuckets>,
    since_ms: Option<u64>,
    bounded: bool,
) -> Option<DayView> {
    day.map(|day| DayView {
        client_calls: day.client_calls,
        failed: day.failed,
        since_ms,
        bounded,
        scan_limit: bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
    })
}

#[derive(serde::Serialize)]
pub(super) struct DeviceView {
    pub(super) id: String,
    pub(super) public_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    pub(super) registered_at_ms: u64,
    pub(super) last_seen_ms: u64,
    /// The AI's calls this machine made in the local calendar day, and how many of them failed:
    /// the fleet's comparison line. Omitted when the day holds no line naming the machine, so a
    /// page draws nothing rather than a zero the read cannot prove. A partial day says `since_ms`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) today: Option<DayView>,
    /// When the console last saw any frame from this device, in Unix milliseconds. `online` is this
    /// moment inside the presence window; a channel that exists but has been silent past it is
    /// offline. Omitted when the console has seen no frame since it started: a device it never heard
    /// has no moment to serve, and a zero or a socket's open time would be an invented one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_frame_ms: Option<u64>,
    /// When the current silence started: the newest `device.left` that no `device.joined` closed.
    ///
    /// The measured DESKTOP-14RJCR8 case: a console restarted mid-outage has no `last_frame_ms`, and
    /// the registry's `last_seen_ms` is the previous channel's open (08:06:04), older than the close
    /// the dead process wrote (08:18:06). This is the newest evidence the console has, so an offline
    /// row can be aged from it. Omitted when the newest boundary for this device is a join (the
    /// silence ended) or when the window holds no boundary at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_left_ms: Option<u64>,
    /// Whether a frame arrived on a live channel inside the presence window.
    pub(super) online: bool,
    /// The service names this device's live channel registered, sorted. Omitted when it registered
    /// none — an older device sends no registration — or when its channel is not online.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) services: Vec<String>,
    /// The version the device announced on its channel, when it announced one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) version: Option<String>,
    /// How the attempt before the last one ended, when the device has said since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_attempt: Option<RetryView>,
    /// The last time this device's channel went away and came back, when the audit proves both ends.
    /// `online` answers "is it up now"; this answers "was it away, and for how long" — the question
    /// an operator asks when they come back to a fleet where nothing looks wrong any more. It is
    /// derived from the audit, so a console restarted mid-outage still has the pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_outage: Option<OutageView>,
    /// The joins and leaves the audit's newest window holds for this machine, with the lines it
    /// read and the span those lines cover. `last_attempt` is the device's own retry note, and only
    /// this console process has it — a console restarted since the device last connected has
    /// forgotten it. The audit file has not, so this is the durable half of the same link-health
    /// story, read from the window the absence pair above comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) channel_activity: Option<ChannelActivityView>,
    /// The machine facts the device last sent over its channel: the operator reads what the device is,
    /// including which sessions are disconnected, without minting a grant to ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) host: Option<serde_json::Value>,
    /// The epoch the device reported applying, once it reports one. Omitted when it never said: a
    /// device that sent nothing has no epoch, and zero would be an invented one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) epoch: Option<u64>,
    /// When that epoch was confirmed, when the console knows it. Omitted for the same reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) epoch_confirmed_at_ms: Option<u64>,
    /// Whether the console still owes this device an epoch fact: it advertised control state and
    /// has not reported applying the workspace's current epoch. `/health` carries the aggregate
    /// counts; this is the per-device answer, and it is always a boolean, never a name.
    pub(super) control_pending: bool,
    /// The device's own update story, as the last frame carried it: the version it runs, the verdict
    /// of its last start and the updater's last answer. Opaque here — the page reads the device's
    /// fields and words — and omitted for a device that never sent one, so "never said" is not an
    /// empty section the page would render as a fact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) update: Option<serde_json::Value>,
}

/// One finished outage, as a page reads it.
///
/// Only a pair the audit proves is a view: a device that has dropped and not come back has no
/// `back_at_ms`, and a window with no join is no absence at all. The two names are the two a menu
/// line compares: how long it was gone, and when it came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutageView {
    pub(crate) away_ms: u64,
    pub(crate) back_at_ms: u64,
    /// Which proof supplied the absence: `console` for a frame-to-frame pair, `device` for the
    /// device's own measurement of a gap this console never paired.
    pub(crate) source: &'static str,
}

/// The audit's paired absences with this process's device claims merged in.
///
/// The merge happens once per fleet read, not once per row: every device in one answer sees the same
/// claims, and a console pair still outranks a device gap for the same machine.
pub(super) fn last_outages_with_claims(
    paired: &HashMap<String, Absence>,
    app: &AppState,
) -> HashMap<String, Absence> {
    let mut absences = paired.clone();
    crate::audit::merge_device_gaps(&mut absences, &app.channels.device_gaps());
    absences
}

/// The fleet's view of an audit absence: `None` when the newest lines hold no join with a left
/// before it, so the page never renders a duration that is still running (or a zero standing in for
/// "never dropped").
pub(super) fn outage_view(absence: Option<Absence>) -> Option<OutageView> {
    absence.map(|absence| OutageView {
        away_ms: absence.away_ms,
        back_at_ms: absence.back_at_ms,
        source: absence.source,
    })
}

/// One machine's join/leave tally, and the window of lines it covers.
///
/// The window is served with the counts because a number without its window would read as all
/// time: 24 joins is a different link on a 1,000-line window than on a 2,000,000-line file, and the
/// page must be able to say which one it drew. `window` is the read's own length — never the cap it
/// asked for — and `span_ms` is the distance between the window's newest and oldest moments, so the
/// tally can be read as a rate. A window whose ends carry no moment carries no `span_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ChannelActivityView {
    pub(crate) joined: u64,
    pub(crate) left: u64,
    pub(crate) window: usize,
    /// The window's newest-to-oldest span in milliseconds. Omitted when an end carries no `ts_ms`,
    /// so the page states the lines it read and invents no duration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) span_ms: Option<u64>,
}

/// The wire view of [`crate::audit::ChannelActivity`]: `None` for a device the window holds no
/// boundary for, so a page draws no count rather than a zero. `read` is the window the counts came
/// from, and both its facts travel with them so the sentence cannot pair a count with another read.
pub(super) fn channel_activity_view(
    activity: Option<crate::audit::ChannelActivity>,
    read: crate::audit::WindowFacts,
) -> Option<ChannelActivityView> {
    activity.map(|activity| ChannelActivityView {
        joined: activity.joined,
        left: activity.left,
        window: read.lines,
        span_ms: read.span_ms,
    })
}
