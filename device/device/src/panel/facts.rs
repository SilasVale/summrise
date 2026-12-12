//! The panel's vocabulary: what the page is told, and one transaction or session as it prints.

use crate::console::RetryNote;

/// The newest audit lines the workspace reads. The device's audit can be 64 MiB; a panel reload is a
/// glance, not a log export, so it reads a bounded tail and says when older lines exist.
pub(crate) const TIMELINE_LINES: usize = 200;

/// One live terminal session, reduced to the facts the page prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionFacts {
    /// `pty`, `ssh` or `serial`, the registry's own spelling.
    pub(crate) kind: String,
    /// The program, `user@host:port`, or the serial port path.
    pub(crate) shell: String,
    /// The session id, `session-<number>`.
    pub(crate) id: String,
    /// The door that opened the session, as a person reads it (`token srm_7f`, `the panel`).
    pub(crate) holder: String,
    /// The session's umbrella goal: a claim with its author, never an instruction.
    pub(crate) goal: Option<String>,
    pub(crate) goal_by: Option<String>,
    /// The transaction that is working on this session now, and the purpose it claims.
    pub(crate) open_txn: Option<String>,
    pub(crate) open_purpose: Option<String>,
    /// The newest call the bounded audit tail records for this session.
    pub(crate) last_call: Option<String>,
    pub(crate) last_call_at_ms: Option<u64>,
    /// Whether the far end is still producing: the registry's own fact.
    pub(crate) alive: bool,
}

/// One transaction as both Rust pages show it: the declaration, the device's observation, and
/// whether the process still holds the record.
///
/// `retained` is the honest answer to "does a receipt exist here?": a group read only from the
/// audit survives a restart, but its receipt does not. The counters are the device's totals (the
/// registry's own), never a count of the rows a bounded window happens to carry.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TxnFact {
    pub(crate) id: String,
    pub(crate) purpose: String,
    pub(crate) author: String,
    pub(crate) session: Option<String>,
    /// The work session minted for a device-scope transaction, when this is a live receipt. An
    /// audit-only group (`retained: false`) never carries one: its receipt died with the process and
    /// no id is invented. A terminal-bound transaction keeps only its `session`.
    pub(crate) work_session: Option<String>,
    pub(crate) state: String,
    pub(crate) reason: Option<String>,
    pub(crate) started_at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
    pub(crate) calls: u64,
    pub(crate) failures: u64,
    pub(crate) refusals: u64,
    pub(crate) duration_ms: u64,
    pub(crate) retained: bool,
}

/// A token id as a person reads it: the first eight characters, never the whole hash.
///
/// A credential id is 64 hex characters; printed whole it is wider than the card that names it and
/// reads as a wall of hex, not as an attribution. A short id (the fixture's `srm_7f`) is unchanged:
/// shortening it would hide a difference the person already sees.
fn token_attribution(id: &str) -> String {
    if id.chars().count() > 8 {
        id.chars().take(8).collect()
    } else {
        id.to_owned()
    }
}

/// A holder as the pages name it. Attribution only: no rank, no person, no permission.
pub(crate) fn holder_label(holder: &summrise_core::Holder) -> String {
    use summrise_core::HolderKind;

    match holder.kind {
        HolderKind::Install => "the install door".to_owned(),
        HolderKind::Panel => "the panel".to_owned(),
        HolderKind::Console => "the console operator".to_owned(),
        HolderKind::Token => match &holder.token_id {
            Some(id) => format!("token {}", token_attribution(id)),
            None => "a client token".to_owned(),
        },
        HolderKind::Grant => "a console grant".to_owned(),
        HolderKind::Mesh => "a mesh peer".to_owned(),
    }
}

/// Everything the panel shows, read from the same sources `/api/panel` reads.
#[derive(Debug)]
pub(crate) struct PanelFacts {
    pub(crate) version: String,
    pub(crate) channel: String,
    pub(crate) sha256: String,
    pub(crate) pid: u32,
    /// Where the device writes its token and state; the page derives the token path from it.
    pub(crate) data_dir: String,
    /// The loopback MCP endpoint a client on this machine connects to.
    pub(crate) mcp_endpoint: String,
    pub(crate) token_file: String,
    pub(crate) token_command: String,
    /// `None` is "the device could not read its state document", not "there is no state".
    pub(crate) state: Option<serde_json::Value>,
    pub(crate) events: Vec<serde_json::Value>,
    /// The audit's newest lines, oldest first, for the workspace. `None` is "the audit could not be
    /// read"; `Some(vec![])` is "the audit has no lines", which the page says differently.
    pub(crate) audit: Option<Vec<serde_json::Value>>,
    /// True when the audit held more lines than [`TIMELINE_LINES`], so the page says older lines are
    /// not shown instead of presenting the tail as the whole record.
    pub(crate) audit_truncated: bool,
    pub(crate) console_attempt: Option<RetryNote>,
    /// The console this machine is linked to, when `console.json` names one.
    pub(crate) console_url: Option<String>,
    pub(crate) sessions: Vec<SessionFacts>,
    /// Every working registry record plus the transactions the audit names: this process's retained
    /// endings and, with `retained: false`, groups read only from the audit — present so the page can
    /// say the receipt is gone, never as a receipt with zero counts.
    pub(crate) txns: Vec<TxnFact>,
    /// This boot's panel token: the page carries it in its meta tag and its form.
    pub(crate) panel_token: String,
}

/// How an enrollment form POST ended, as the redirect query spells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum EnrollOutcome {
    /// The console link and token were written.
    Enrolled,
    /// The enrollment was refused; the value is the stable code the redirect carries.
    Failed(String),
}

/// The token file's path and the command that reads it, for a client on this machine.
///
/// The command is the platform's shell spelling: the panel is read by a person at the machine, and
/// the page has no other way to know which shell they have.
pub(crate) fn token_facts(data_dir: &str) -> (String, String) {
    let separator = if data_dir.contains('\\') { '\\' } else { '/' };
    let base = data_dir.trim_end_matches(['/', '\\']);
    let token_file = format!("{base}{separator}token");
    let command = if separator == '\\' {
        format!("Get-Content \"{token_file}\"")
    } else {
        format!("cat \"{token_file}\"")
    };

    (token_file, command)
}
