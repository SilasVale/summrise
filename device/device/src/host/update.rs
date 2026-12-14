//! The device's own update story: what `state.json`, the pointer and the version sidecars say
//! about the running version, the last verdict, the last update and the launcher's repairs.
//!
//! Split from `host.rs` (second cut). `super::*` brings the parent imports.

use super::*;

/// The launcher's baseline layout, relative to the install root. The writer's spelling of these
/// names is `device/launch/src/paths.rs`.
const BASELINE_DIR: &str = "baseline";
const BASELINE_SIDECAR: &str = "baseline.json";

/// How many of the launcher's repairs the facts keep. A repair is rare; five is enough to show a
/// device that keeps coming back, and it bounds what a long log costs the facts.
const RECENT_REPAIRS: usize = 5;

/// The device's own update story, read from `<data>/state.json`, or `None` when it cannot be read.
///
/// The facts are the ones an operator cannot get from the console otherwise:
///
/// * `current` — the version this process actually runs, from `install.version` (the launcher's
///   `--release-version` argv, not this build's compile-time version);
/// * `verdict` — `lastVerdict`'s outcome and detail, the sentence the device wrote about its last
///   start or the updater's last answer;
/// * `last_update` — `update.to`/`outcome`/`lastResultAtMs`, present once the app has recorded a
///   result: a folded swap answer, or the version change its own claimed start proves (the versioned
///   handoff writes no result file). A staged release is not a result, and `to` alone would read as
///   one;
/// * `last_check` — `update.lastCheck`'s `atMs` and `trigger`, present when the state records a
///   check. It is a separate fact from `last_update`: a machine that looked and found nothing has
///   checked without producing a result, and the console must be able to say when it last looked;
/// * `rolled_back_to` — present only when that last answer was `rolled_back`, and naming the version
///   the device is now running: the swap result names the candidate that failed, and the version
///   that took its place is the one this process started from.
///
/// Nothing is inferred beyond that: a field the state does not have is absent, and a document that
/// does not parse yields no section at all.
pub fn update_story(data: &Path) -> Option<serde_json::Value> {
    let document = std::fs::read_to_string(data.join(crate::store::STATE_FILE)).ok()?;
    let state = State::parse(&document).ok()?;
    let mut story = serde_json::Map::new();
    let current = state.install.version;
    story.insert("current".to_owned(), current.clone().into());
    story.insert(
        "verdict".to_owned(),
        serde_json::json!({
            "outcome": verdict_outcome(state.last_verdict.outcome),
            "detail": state.last_verdict.detail,
        }),
    );
    if let (Some(outcome), Some(at_ms)) = (state.update.outcome, state.update.last_result_at_ms) {
        let mut last = serde_json::Map::new();
        if let Some(to) = state.update.to {
            last.insert("to".to_owned(), to.into());
        }
        last.insert("outcome".to_owned(), update_outcome(outcome).into());
        last.insert("at_ms".to_owned(), at_ms.into());
        story.insert("last_update".to_owned(), serde_json::Value::Object(last));
        if outcome == UpdateOutcome::RolledBack {
            story.insert("rolled_back_to".to_owned(), current.into());
        }
    }
    // The last check is separate from the last result: a device that checked today and found
    // nothing new has no result to fold in, and its panel/console must still say it looked. Absent
    // when the state document predates the field, so "not recorded" is not drawn as "never".
    if let Some(check) = state.update.last_check {
        story.insert(
            "last_check".to_owned(),
            serde_json::json!({
                "at_ms": check.at_ms,
                "trigger": check.trigger.as_str(),
            }),
        );
    }
    Some(serde_json::Value::Object(story))
}

/// The state document's verdict outcome, in the wire words `summrise-core` writes.
///
/// Spelled here rather than serialized through `serde` so a new variant in the core enum is a
/// compile error in this frame instead of a silently missing word on the wire.
fn verdict_outcome(outcome: VerdictOutcome) -> &'static str {
    match outcome {
        VerdictOutcome::Ok => "ok",
        VerdictOutcome::Repaired => "repaired",
        VerdictOutcome::NeedsAttention => "needs_attention",
    }
}

/// The state document's update outcome, in the wire words `summrise-core` writes.
fn update_outcome(outcome: UpdateOutcome) -> &'static str {
    match outcome {
        UpdateOutcome::Applied => "applied",
        UpdateOutcome::RolledBack => "rolled_back",
        UpdateOutcome::Refused => "refused",
    }
}

/// What the launcher's records say, for display.
///
/// `current` is the running release. On a versioned install (`<install>/current.txt` is present) it
/// is `{version, channel}` from `<install>/versions/<name>/summrise-device.json`, where `<name>` is
/// named by the pointer — the baseline generation sidecar is deliberately not used there, because a
/// pointer-only upgrade leaves it frozen at an older release. A legacy flat install (no pointer)
/// keeps reporting the launcher's `baseline/current/baseline.json` generation. `previous` follows
/// the launcher's real rollback pointer `<install>/previous.txt` instead: the legacy
/// `baseline/previous/baseline.json` is a generation that forward-only version swaps never rotate,
/// so it would report a version the launcher can no longer boot. `pending` remains a baseline
/// generation: a pair staged and not yet proven. Only `version` and `channel` are read from a
/// sidecar; the shape of the block is unchanged.
///
/// `last_swap` is the launcher's last swap result and `repairs` the newest restores it made from a
/// baseline generation; both are read from the launcher's files under the install root.
///
/// This does not verify the sidecar's signature. The launcher verified it before it wrote the pair;
/// this reports what the launcher wrote, a fact for the console and not a trust decision. A missing,
/// unreadable or malformed sidecar is `null` for that generation, and one bad file never hides the
/// other two. A pointer that is invalid falls back to the legacy generation state; a valid pointer
/// whose version sidecar is missing, unreadable or malformed is `null` rather than the stale
/// baseline value.
pub(crate) fn update_state(install: &Path) -> serde_json::Value {
    serde_json::json!({
        "current": current_state(install),
        "previous": previous_state(install),
        "pending": generation_state(install, "pending"),
        "last_swap": last_swap(install),
        "repairs": repairs(install),
    })
}

/// The launcher's last swap, from `<install>/swap.result.json`, or `null`.
///
/// The four fields the console shows are copied; `sha256` stays in the launcher's file. The result
/// is the launcher's answer to one request, and a result it did not write — missing, torn, or an
/// outcome this build does not know — is `null` rather than an inferred restart.
pub(crate) fn last_swap(install: &Path) -> serde_json::Value {
    let Ok(text) = std::fs::read_to_string(swap_result_path(install)) else {
        return serde_json::Value::Null;
    };
    let Ok(result) = serde_json::from_str::<SwapResult>(&text) else {
        return serde_json::Value::Null;
    };
    let mut swap = serde_json::Map::new();
    swap.insert(
        "outcome".to_owned(),
        match result.outcome {
            SwapOutcome::Applied => "applied",
            SwapOutcome::RolledBack => "rolled_back",
            SwapOutcome::Refused => "refused",
        }
        .into(),
    );
    swap.insert("at_ms".to_owned(), result.at_ms.into());
    if let Some(version) = result.version {
        swap.insert("version".to_owned(), version.into());
    }
    if let Some(reason) = result.reason {
        swap.insert("reason".to_owned(), reason.into());
    }
    serde_json::Value::Object(swap)
}

/// One line of `<install>/repair.log`, as the launcher writes it.
///
/// `kind` must be `"repaired"` and `from` must be a generation this build knows; the app's own
/// reader (`store::read_new_repairs`) applies the same predicate, because a line from a newer
/// writer or a damaged line is not a repair this build can read. `kind` is not copied to the facts
/// — the file's name already says why the line is there — and `ts_ms` is reported as `at_ms`.
#[derive(serde::Deserialize)]
struct RepairLine {
    ts_ms: u64,
    kind: String,
    #[serde(rename = "from")]
    from: String,
    sha256: String,
}

/// The launcher's repairs, newest first, at most [`RECENT_REPAIRS`] of them.
///
/// `<install>/repair.log` is one JSON line per restore, appended by the launcher. It is read a line
/// at a time and only the newest few are kept, so a log that has grown for years costs one line of
/// memory. A missing or unreadable log is an empty list. A line that does not parse — the tail of an
/// append still in flight — and a line whose kind or source this build does not know are skipped
/// rather than guessed at.
pub(crate) fn repairs(install: &Path) -> serde_json::Value {
    let Ok(file) = std::fs::File::open(install.join(crate::store::REPAIR_LOG_FILE)) else {
        return serde_json::Value::Array(Vec::new());
    };
    let mut newest: Vec<RepairLine> = Vec::with_capacity(RECENT_REPAIRS);
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else {
            return serde_json::Value::Array(Vec::new());
        };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<RepairLine>(&line) else {
            continue;
        };
        if record.kind != "repaired" || !matches!(record.from.as_str(), "baseline" | "previous") {
            continue;
        }
        if newest.len() == RECENT_REPAIRS {
            newest.remove(0);
        }
        newest.push(record);
    }
    newest.reverse();
    let repairs: Vec<serde_json::Value> = newest
        .into_iter()
        .map(|record| {
            serde_json::json!({
                "at_ms": record.ts_ms,
                "from": record.from,
                "sha256": record.sha256,
            })
        })
        .collect();
    serde_json::Value::Array(repairs)
}

/// The two fields of a generation's sidecar that the console shows.
///
/// The launcher writes `sha256` and `signature` beside them; a document that names only these two
/// leaves the rest unread rather than copying the launcher's evidence into the facts.
#[derive(serde::Deserialize)]
struct SidecarVersion {
    version: String,
    channel: String,
}

/// One generation's `{version, channel}`, or `null` when the sidecar cannot be read or parsed.
fn generation_state(install: &Path, generation: &str) -> serde_json::Value {
    let path = install
        .join(BASELINE_DIR)
        .join(generation)
        .join(BASELINE_SIDECAR);
    let Ok(text) = std::fs::read_to_string(path) else {
        return serde_json::Value::Null;
    };
    let Ok(sidecar) = serde_json::from_str::<SidecarVersion>(&text) else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "version": sidecar.version,
        "channel": sidecar.channel,
    })
}

/// The running release's `{version, channel}`, or `null` when a versioned install's sidecar cannot
/// be read or parsed.
///
/// `current.txt` names the release a versioned install boots; the launcher writes it on every
/// pointer-only upgrade but never rotates `baseline/current/baseline.json`, so the generation
/// sidecar is frozen at the last baseline rotation and must not be reported as the running version.
/// A flat install has no pointer and keeps the legacy generation value. A present-but-invalid
/// pointer is treated as no valid pointer (legacy fallback); a valid pointer whose version sidecar
/// is missing, unreadable or malformed is `null` — never the stale baseline value.
fn current_state(install: &Path) -> serde_json::Value {
    let Ok(text) = std::fs::read_to_string(install.join(crate::update::CURRENT_POINTER)) else {
        return generation_state(install, "current");
    };
    let Some(name) = pointer_version_name(&text) else {
        return generation_state(install, "current");
    };
    let Ok(text) = std::fs::read_to_string(crate::update::version_sidecar_path(install, &name))
    else {
        return serde_json::Value::Null;
    };
    let Ok(sidecar) = serde_json::from_str::<SidecarVersion>(&text) else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "version": sidecar.version,
        "channel": sidecar.channel,
    })
}

/// The version-directory name a pointer line names, or `None` when the line is not a valid pointer.
///
/// Mirrors the launcher's `parse_pointer`/`validate_version_name` (`device/launch/src/lib.rs`): trim
/// the line; empty or multi-line is invalid; a leading `versions/` or `versions\` (ASCII
/// case-insensitive) plus one separator is optional; only the last path component is used. The name
/// must be non-empty, at most 128 bytes, and contain no leading dot, trailing dot or space, control
/// character, or Windows reserved character (`/ \ : * ? " < > |`). Refusing these names is what keeps
/// an attacker-writable pointer from being interpolated into a path outside `versions/`.
fn pointer_version_name(text: &str) -> Option<String> {
    let line = text.trim();
    if line.is_empty() || line.contains('\n') || line.contains('\r') {
        return None;
    }
    let name = if let Some(head) = line.get(..8) {
        if head.eq_ignore_ascii_case("versions") {
            let rest = &line[8..];
            rest.strip_prefix('/')
                .or_else(|| rest.strip_prefix('\\'))
                .unwrap_or(rest)
        } else {
            line
        }
    } else {
        line
    };
    if name.is_empty()
        || name.len() > 128
        || name.starts_with('.')
        || name.ends_with('.')
        || name.ends_with(' ')
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
    {
        return None;
    }
    Some(name.to_owned())
}

/// The rollback target the launcher will actually use, from `<install>/previous.txt`.
///
/// The pointer is the launcher's own record, so a forward-only version swap moves it even though
/// the legacy `baseline/previous/baseline.json` stays behind. The channel comes from the named
/// version's sidecar; the legacy generation is only consulted for a channel when that sidecar is
/// absent. The legacy generation supplies the whole answer only when the pointer file is absent —
/// a pre-versioned install. A pointer that exists but is unusable is `null`: the device cannot say,
/// rather than reporting a version it does not have.
fn previous_state(install: &Path) -> serde_json::Value {
    match read_pointer(install, PREVIOUS_POINTER) {
        PointerVersion::Missing => generation_state(install, "previous"),
        PointerVersion::Version(version) => {
            let channel = version_channel(install, &version).or_else(|| {
                generation_state(install, "previous")
                    .get("channel")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            });
            match channel {
                Some(channel) => serde_json::json!({ "version": version, "channel": channel }),
                None => serde_json::Value::Null,
            }
        }
        PointerVersion::Unusable => serde_json::Value::Null,
    }
}

/// The channel the launcher's version sidecar names, or `None` when it cannot be read.
fn version_channel(install: &Path, version: &str) -> Option<String> {
    let text = std::fs::read_to_string(
        install
            .join(VERSIONS_DIR)
            .join(version)
            .join(VERSION_SIDECAR),
    )
    .ok()?;
    let sidecar: serde_json::Value = serde_json::from_str(&text).ok()?;
    sidecar.get("channel")?.as_str().map(str::to_owned)
}
