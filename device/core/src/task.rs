//! Tasks: what an AI client says it is doing, and the bounds on what it may say.
//!
//! A **task** is one AI work episode: an id, a title, an optional ordered plan, its holder, the
//! sessions and calls it owns, and a state. The Task API is the public face of the working
//! transaction (`txn` stays the internal envelope). This module owns the values and the validation
//! rules; the live records live in the device's `TxnRegistry`, beside the transactions they stand
//! for, because one task is one working transaction and the two move together under one lock.
//!
//! Everything a client writes here is **untrusted display text**: titles, plan step titles and
//! reasons are trimmed, length-capped, single-line and control-free, and are never parsed,
//! routed on, or used to authorize anything. A plan is `[{ "title": "..." }]` on output; input also
//! accepts bare strings for each step and normalizes them to the object shape.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Longest a task title may be, in characters after trimming.
pub const TASK_TITLE_MAX_CHARS: usize = 200;
/// Longest one plan step title may be, in characters after trimming.
pub const TASK_STEP_TITLE_MAX_CHARS: usize = 80;
/// Most steps one plan may declare.
pub const TASK_PLAN_MAX_STEPS: usize = 12;
/// Longest a task end reason may be, in characters after trimming.
pub const TASK_REASON_MAX_CHARS: usize = 200;
/// Longest a `task.begin` idempotency key may be, in characters after trimming.
pub const TASK_KEY_MAX_CHARS: usize = 128;
/// Longest an attributed client name may be after stripping control characters.
pub const TASK_CLIENT_NAME_MAX_CHARS: usize = 64;
/// Longest an attributed client version may be after stripping control characters.
pub const TASK_CLIENT_VERSION_MAX_CHARS: usize = 32;
/// Ended tasks kept for `task.status`/`task.list`, oldest evicted first (D13).
pub const MAX_RETAINED_TASKS: usize = 64;
/// Working tasks one holder may own at once; the device-wide cap is `MAX_OPEN_TXNS`.
pub const MAX_OPEN_TASKS_PER_HOLDER: usize = 8;
/// Idle expiry for `running` tasks (paused included; `handed_over` never expires). Operator Q4.
pub const TASK_IDLE_TIMEOUT_MS: i64 = 30 * 60 * 1000;
/// The smallest idle bound `task.begin {idle_timeout_ms}` may request: five minutes.
pub const TASK_IDLE_MIN_MS: i64 = 5 * 60 * 1000;
/// The largest idle bound `task.begin {idle_timeout_ms}` may request: two hours.
pub const TASK_IDLE_MAX_MS: i64 = 2 * 60 * 60 * 1000;
/// Capacity pressure may evict a resting running task only after this much quiet (D9).
pub const TASK_CAPACITY_EVICT_IDLE_MS: i64 = 5 * 60 * 1000;
/// Session attributions one task may carry (bounded so a runaway client cannot grow the record).
///
/// This is a per-task quota, not a per-client one: a bare AI call that needs a new session while
/// its current automatic task is full rotates to a fresh automatic task (see `task_lifecycle`).
pub const MAX_TASK_SESSIONS: usize = 128;
/// `task.list` returns at most this many summaries when no `limit` is given.
pub const TASK_LIST_DEFAULT_LIMIT: usize = 20;
/// `task.list` never returns more than this many summaries.
pub const TASK_LIST_MAX_LIMIT: usize = 64;

/// The fallback attribution name for a local `/mcp` client that sent no `clientInfo`.
pub const LOCAL_AI_CLIENT_NAME: &str = "本机 AI";
/// The fallback attribution name for a group `/mcp/all` fleet-token client with no captured name.
pub const FLEET_TOKEN_CLIENT_NAME: &str = "fleet token";

/// The device's own wire id reduced to the 16 lowercase hex characters a task id carries.
///
/// A 64-hex device id contributes its first 16 characters; anything shorter (a test label) is
/// folded with FNV-1a into 16 hex characters so the prefix is always present and stable.
pub fn device_prefix(device_id: &str) -> String {
    let trimmed = device_id.trim();
    if trimmed.len() >= 16 && trimmed.as_bytes()[..16].iter().all(u8::is_ascii_hexdigit) {
        return trimmed[..16].to_ascii_lowercase();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in trimmed.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// A boot token [`TaskId::parse`] accepts: 1..=16 lowercase alphanumerics; anything else is
/// folded to 16 lowercase hex (FNV-1a) so a test or caller boot can never mint an unparseable id.
fn normalized_boot(boot: &str) -> String {
    if (1..=16).contains(&boot.len())
        && boot
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        return boot.to_owned();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in boot.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// A task id: `task-<device16>-<boot>-<seq>`, where `device16` is the minting device's 16-hex
/// prefix, `boot` the boot nonce and `seq` a boot-scoped counter. Public id data, never a secret.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct TaskId(String);

impl TaskId {
    /// Wrap a value the device minted or already validated.
    pub fn new(value: impl Into<String>) -> TaskId {
        TaskId(value.into())
    }

    /// Mint the next task id for this device and boot.
    ///
    /// `boot` must be 1..=16 lowercase alphanumerics for [`TaskId::parse`] to accept the id; any
    /// other value (a test registry's descriptive boot, or an unexpected caller) is folded by
    /// FNV-1a to a 16-hex boot token so every minted id always round-trips through `parse`.
    pub fn mint(device_id: &str, boot: &str, seq: u64) -> TaskId {
        let boot = normalized_boot(boot);
        TaskId(format!("task-{}-{boot}-{seq}", device_prefix(device_id)))
    }

    /// Parse and validate a task id's shape, or `None`.
    ///
    /// The shape is closed: `task-`, sixteen lowercase hex characters, a dash, a 1..=16 character
    /// lowercase alphanumeric boot nonce, a dash, and a positive decimal sequence. A string that
    /// does not match names no task.
    pub fn parse(text: &str) -> Option<TaskId> {
        let rest = text.strip_prefix("task-")?;
        let (prefix_and_boot, seq) = rest.rsplit_once('-')?;
        if seq.is_empty()
            || seq.len() > 20
            || !seq.bytes().all(|byte| byte.is_ascii_digit())
            || seq.parse::<u64>().ok()? == 0
        {
            return None;
        }
        let (device, boot) = prefix_and_boot.rsplit_once('-')?;
        if device.len() != 16
            || !device
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return None;
        }
        if boot.is_empty()
            || boot.len() > 16
            || !boot
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() && !byte.is_ascii_uppercase())
        {
            return None;
        }
        Some(TaskId(text.to_owned()))
    }

    /// The string form.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The minting device's 16-hex prefix, when this is a well-formed id.
    pub fn device_prefix(&self) -> Option<&str> {
        TaskId::parse(&self.0)?;
        self.0.get("task-".len().."task-".len() + 16)
    }
}

impl std::fmt::Display for TaskId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Where a task came from: an explicit `task.begin`, an automatic ad-hoc task created for a bare
/// AI call, or the legacy transaction path (reserved for the compatibility plane).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskOrigin {
    /// The client opened it with `task.begin`.
    Api,
    /// The device opened it for a bare AI call that had no task context.
    Auto,
    /// A compatibility-plane task (not minted by the final Task API).
    LegacyTxn,
}

impl TaskOrigin {
    /// The wire spelling used in events and page summaries.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskOrigin::Api => "api",
            TaskOrigin::Auto => "auto",
            TaskOrigin::LegacyTxn => "legacy_txn",
        }
    }
}

/// The closed task state set (D5: paused is a flag on `running`, not a state).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    /// The task is open and admits its holder's calls.
    Running,
    /// The operator took the task's sessions over; only the effective holder may act.
    HandedOver,
    /// The holder declared the work done.
    Completed,
    /// The holder declared the attempt did not achieve its purpose.
    Aborted,
    /// The idle reaper ended the task.
    Expired,
}

impl TaskState {
    /// The wire spelling used in answers, audit rows and events.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Running => "running",
            TaskState::HandedOver => "handed_over",
            TaskState::Completed => "completed",
            TaskState::Aborted => "aborted",
            TaskState::Expired => "expired",
        }
    }

    /// Whether the state is terminal (`completed`, `aborted`, `expired`).
    pub fn is_ended(self) -> bool {
        matches!(
            self,
            TaskState::Completed | TaskState::Aborted | TaskState::Expired
        )
    }
}

/// One declared plan step: a short title, nothing else. Serialized as `{ "title": "..." }`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PlanStep {
    /// What this step is for, 1..=80 characters, single line.
    pub title: String,
}

/// A declared plan, in order: at most [`TASK_PLAN_MAX_STEPS`] steps.
pub type Plan = Vec<PlanStep>;

/// Why task text was refused. The value itself is never echoed in the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskTextError {
    /// Empty after trimming.
    Empty,
    /// Longer than the field's cap.
    TooLong(usize),
    /// Multi-line or carries a control character.
    Control,
    /// A plan that is not an array of `{title}` objects or bare strings.
    PlanShape,
    /// More steps than a plan may declare.
    TooManySteps,
}

impl TaskTextError {
    /// The wire code an argument refusal carries (the JSON-RPC layer turns it into `-32602`).
    pub fn code(self) -> &'static str {
        match self {
            TaskTextError::Empty | TaskTextError::TooLong(_) | TaskTextError::Control => {
                "invalid_text"
            }
            TaskTextError::PlanShape | TaskTextError::TooManySteps => "invalid_plan",
        }
    }
}

impl std::fmt::Display for TaskTextError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskTextError::Empty => formatter.write_str("must not be empty"),
            TaskTextError::TooLong(max) => {
                write!(formatter, "must be at most {max} characters")
            }
            TaskTextError::Control => {
                formatter.write_str("must be one line with no control characters")
            }
            TaskTextError::PlanShape => formatter.write_str(
                "must be an array of steps, each a {title} object or a string naming the step",
            ),
            TaskTextError::TooManySteps => {
                write!(formatter, "must have at most {TASK_PLAN_MAX_STEPS} steps")
            }
        }
    }
}

/// Whether a character is a display hazard in untrusted task text: a control character, a
/// bidi override/isolate, a zero-width joiner/marker, the BOM, or a line/paragraph separator.
///
/// Titles, plan steps, reasons, keys and client names are rendered on the page and in AI-facing
/// text. Control characters break lines; bidi overrides and invisible format characters can
/// visually spoof a title or hide text; U+2028/U+2029 are line breaks to some readers. Task text
/// refuses them; client attribution strips them.
pub fn is_display_hazard(ch: char) -> bool {
    ch.is_control()
        || matches!(
            ch,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// Validate one bounded single-line text field: trimmed, 1..=`cap` characters, no control or
/// display-hazard characters. Returns the trimmed value.
pub fn bounded_task_text(text: &str, cap: usize) -> Result<String, TaskTextError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(TaskTextError::Empty);
    }
    if trimmed.chars().count() > cap {
        return Err(TaskTextError::TooLong(cap));
    }
    if trimmed.chars().any(is_display_hazard) {
        return Err(TaskTextError::Control);
    }
    Ok(trimmed.to_owned())
}

/// Validate a task title (`1..=200`, single line, no control characters).
pub fn validate_title(text: &str) -> Result<String, TaskTextError> {
    bounded_task_text(text, TASK_TITLE_MAX_CHARS)
}

/// Validate an end reason (`1..=200`, single line, no control characters).
pub fn validate_reason(text: &str) -> Result<String, TaskTextError> {
    bounded_task_text(text, TASK_REASON_MAX_CHARS)
}

/// Validate a plan step title (`1..=80`, single line, no control characters).
pub fn validate_step_title(text: &str) -> Result<String, TaskTextError> {
    bounded_task_text(text, TASK_STEP_TITLE_MAX_CHARS)
}

/// Validate an idempotency key (`1..=128`, single line, no control characters).
pub fn validate_key(text: &str) -> Result<String, TaskTextError> {
    bounded_task_text(text, TASK_KEY_MAX_CHARS)
}

/// Normalize a plan input to the canonical object shape.
///
/// The value must be an array of at most [`TASK_PLAN_MAX_STEPS`] steps; each step is either a bare
/// string or an object with exactly the one `title` string. An empty array is accepted as "no
/// plan" (`Ok(None)`): `task.update` uses it to clear the plan, and `task.begin` treats it as no
/// plan. Every step title is validated like any other bounded text.
pub fn parse_plan_input(value: &Value) -> Result<Option<Plan>, TaskTextError> {
    let Some(items) = value.as_array() else {
        return Err(TaskTextError::PlanShape);
    };
    if items.len() > TASK_PLAN_MAX_STEPS {
        return Err(TaskTextError::TooManySteps);
    }
    if items.is_empty() {
        return Ok(None);
    }
    let mut plan = Vec::with_capacity(items.len());
    for item in items {
        let title = match item {
            Value::String(text) => text.as_str(),
            Value::Object(object) => {
                if object.len() != 1 {
                    return Err(TaskTextError::PlanShape);
                }
                match object.get("title") {
                    Some(Value::String(text)) => text.as_str(),
                    _ => return Err(TaskTextError::PlanShape),
                }
            }
            _ => return Err(TaskTextError::PlanShape),
        };
        plan.push(PlanStep {
            title: validate_step_title(title)?,
        });
    }
    Ok(Some(plan))
}

/// What a client said about itself in `initialize` — display attribution only, never identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientAttribution {
    /// Bounded single-line client name.
    pub name: String,
    /// Bounded single-line client version, when the client sent one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl ClientAttribution {
    /// Bound and sanitize a client's self-description: control characters are stripped, the
    /// result is trimmed and capped, and an empty name becomes `None` (the caller falls back).
    pub fn sanitized(name: &str, version: Option<&str>) -> Option<ClientAttribution> {
        let clean = |text: &str, cap: usize| -> String {
            let stripped: String = text.chars().filter(|c| !is_display_hazard(*c)).collect();
            let trimmed = stripped.trim();
            trimmed
                .chars()
                .take(cap)
                .collect::<String>()
                .trim()
                .to_owned()
        };
        let name = clean(name, TASK_CLIENT_NAME_MAX_CHARS);
        if name.is_empty() {
            return None;
        }
        let version = version
            .map(|value| clean(value, TASK_CLIENT_VERSION_MAX_CHARS))
            .filter(|value| !value.is_empty());
        Some(ClientAttribution { name, version })
    }

    /// The fallback attribution for a door with no captured `clientInfo`.
    pub fn fallback(name: &str) -> ClientAttribution {
        ClientAttribution {
            name: name.to_owned(),
            version: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn titles_are_trimmed_bounded_single_line_and_control_free() {
        assert_eq!(
            validate_title("  fix checkout layout  ").unwrap(),
            "fix checkout layout"
        );
        assert_eq!(
            validate_title(&"a".repeat(200)).unwrap().chars().count(),
            200
        );
        assert_eq!(
            validate_title(&"a".repeat(201)),
            Err(TaskTextError::TooLong(200))
        );
        assert_eq!(validate_title("   "), Err(TaskTextError::Empty));
        assert_eq!(
            validate_title("line one\nline two"),
            Err(TaskTextError::Control)
        );
        assert_eq!(validate_title("tab\there"), Err(TaskTextError::Control));
        assert_eq!(validate_title("bell\u{7}"), Err(TaskTextError::Control));
        assert_eq!(
            validate_reason("the attempt did not achieve its purpose")
                .unwrap()
                .as_str(),
            "the attempt did not achieve its purpose"
        );
        assert_eq!(
            validate_reason(&"r".repeat(201)),
            Err(TaskTextError::TooLong(200))
        );
        assert_eq!(
            validate_step_title(&"s".repeat(80))
                .unwrap()
                .chars()
                .count(),
            80
        );
        assert_eq!(
            validate_step_title(&"s".repeat(81)),
            Err(TaskTextError::TooLong(80))
        );
        assert_eq!(validate_key("  key-1 ").unwrap(), "key-1");
        assert_eq!(validate_key(""), Err(TaskTextError::Empty));
    }

    #[test]
    fn a_plan_accepts_objects_and_bare_strings_and_normalizes_to_objects() {
        let from_objects =
            parse_plan_input(&json!([{"title": "open"}, {"title": "edit"}])).unwrap();
        let from_strings = parse_plan_input(&json!(["open", "edit"])).unwrap();
        assert_eq!(from_objects, from_strings);
        let plan = from_objects.expect("a plan");
        assert_eq!(
            serde_json::to_value(&plan).unwrap(),
            json!([{"title": "open"}, {"title": "edit"}])
        );

        assert_eq!(
            parse_plan_input(&json!([])).unwrap(),
            None,
            "an empty plan clears/none"
        );
        let too_many: Vec<String> = (0..13).map(|n| format!("step {n}")).collect();
        assert_eq!(
            parse_plan_input(&json!(too_many)),
            Err(TaskTextError::TooManySteps)
        );
        assert_eq!(
            parse_plan_input(&json!("not-a-plan")),
            Err(TaskTextError::PlanShape)
        );
        assert_eq!(
            parse_plan_input(&json!([{"name": "open"}])),
            Err(TaskTextError::PlanShape)
        );
        assert_eq!(
            parse_plan_input(&json!([{"title": "open", "extra": 1}])),
            Err(TaskTextError::PlanShape)
        );
        assert_eq!(
            parse_plan_input(&json!([{"title": 7}])),
            Err(TaskTextError::PlanShape)
        );
        assert_eq!(
            parse_plan_input(&json!([{"title": "a\nb"}])),
            Err(TaskTextError::Control)
        );
        assert_eq!(parse_plan_input(&json!([""])), Err(TaskTextError::Empty));
        assert_eq!(
            parse_plan_input(&json!([{"title": "  "}])),
            Err(TaskTextError::Empty)
        );
        let long = vec![format!("x{}", "y".repeat(80))];
        assert_eq!(
            parse_plan_input(&json!(long)),
            Err(TaskTextError::TooLong(80))
        );
    }

    #[test]
    fn task_ids_mint_with_the_device_prefix_and_parse_only_the_closed_shape() {
        let device = "0123456789abcdef".repeat(4);
        let id = TaskId::mint(&device, "abcdef", 7);
        assert_eq!(id.as_str(), "task-0123456789abcdef-abcdef-7");
        assert_eq!(id.device_prefix(), Some("0123456789abcdef"));
        assert_eq!(TaskId::parse(id.as_str()), Some(id.clone()));
        assert_eq!(TaskId::parse(&id.to_string()), Some(id));

        // A short/test device id is folded deterministically; the id still parses.
        let folded = TaskId::mint("test", "boot", 1);
        assert_eq!(folded.device_prefix().unwrap().len(), 16);
        assert_eq!(TaskId::parse(folded.as_str()), Some(folded));

        for bad in [
            "",
            "task-",
            "task-0123456789abcdef-abcdef-0",
            "task-0123456789ABCDEF-abcdef-1",
            "task-0123456789abcde-abcdef-1",
            "task-0123456789abcdef-ABCDEF-1",
            "task-0123456789abcdef-abcdef-x",
            "txn-0123456789abcdef-abcdef-1",
            "task-0123456789abcdef-abcdef-1-extra",
        ] {
            assert_eq!(TaskId::parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            TaskId::parse("task-0123456789abcdef-boot-2")
                .unwrap()
                .as_str(),
            "task-0123456789abcdef-boot-2"
        );
    }

    #[test]
    fn client_attribution_is_bounded_single_line_and_optional() {
        let client = ClientAttribution::sanitized("  Claude\tDesktop  ", Some("1.0\n")).unwrap();
        assert_eq!(client.name, "ClaudeDesktop");
        assert_eq!(client.version.as_deref(), Some("1.0"));
        assert_eq!(ClientAttribution::sanitized("   ", Some("1")), None);
        let long = ClientAttribution::sanitized(&"n".repeat(100), Some(&"v".repeat(100))).unwrap();
        assert_eq!(long.name.chars().count(), 64);
        assert_eq!(long.version.unwrap().chars().count(), 32);
        assert_eq!(
            ClientAttribution::fallback(LOCAL_AI_CLIENT_NAME).name,
            "本机 AI"
        );
        assert_eq!(
            ClientAttribution::fallback(FLEET_TOKEN_CLIENT_NAME).version,
            None
        );
        assert_eq!(
            serde_json::to_value(ClientAttribution::fallback("x")).unwrap(),
            json!({"name": "x"})
        );
    }

    #[test]
    fn states_and_origins_have_the_wire_spellings() {
        for (state, text) in [
            (TaskState::Running, "running"),
            (TaskState::HandedOver, "handed_over"),
            (TaskState::Completed, "completed"),
            (TaskState::Aborted, "aborted"),
            (TaskState::Expired, "expired"),
        ] {
            assert_eq!(state.as_str(), text);
            assert_eq!(serde_json::to_value(state).unwrap(), json!(text));
            assert_eq!(
                serde_json::from_value::<TaskState>(json!(text)).unwrap(),
                state
            );
        }
        assert!(
            TaskState::Completed.is_ended()
                && TaskState::Aborted.is_ended()
                && TaskState::Expired.is_ended()
        );
        assert!(!TaskState::Running.is_ended() && !TaskState::HandedOver.is_ended());
        for (origin, text) in [
            (TaskOrigin::Api, "api"),
            (TaskOrigin::Auto, "auto"),
            (TaskOrigin::LegacyTxn, "legacy_txn"),
        ] {
            assert_eq!(origin.as_str(), text);
            assert_eq!(serde_json::to_value(origin).unwrap(), json!(text));
        }
    }
}
