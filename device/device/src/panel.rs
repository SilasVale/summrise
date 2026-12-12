//! The device's own panel, rendered in Rust.
//!
//! The page is a function of [`PanelFacts`]: the HTTP handler reads every fact once, then renders
//! it, so a browser reload is a fresh read and an enrollment is a plain form POST followed by a
//! redirect. Browser scripts render terminal bytes and copy text already present in the document.

#[cfg(test)]
use chrono::{Local, TimeZone};
use maud::{html, Markup, PreEscaped, DOCTYPE};

use crate::console::RetryNote;
#[cfg(test)]
use crate::panel_workspace;

mod style;
mod view;

use self::view::render_with_view;
pub(crate) use self::view::{call_pairs, local_at};

#[cfg(test)]
use self::view::{diagnostics, final_view};

/// The newest audit lines the workspace reads. The device's audit can be 64 MiB; a panel reload is a
/// glance, not a log export, so it reads a bounded tail and says when older lines exist.
pub(crate) const TIMELINE_LINES: usize = 200;

pub(crate) use self::style::style_sheet;

#[cfg(test)]
pub(crate) use self::style::{
    COMPONENTS, FINAL_P1, FINAL_PHONE_APP_BAR, FINAL_S5, MACOS_V2, MACOS_V2_LAYOUT, OPS_PARITY,
    S5_DEVICE, S5_DEVICE_COMPONENTS,
};

/// The brand mark, the same SVG every surface of the product shows. It is markup, not data.
const BRAND_MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48" aria-hidden="true" focusable="false">
  <!-- Summrise brand mark (R48 pick N3b, 2026-12-10): filled squared S + sun arc over the top
       terminal. Inline master A: S follows currentColor (ink on light, white on dark);
       sun arc stays fixed #e8590c. File/img surfaces carry baked tile master B instead
       (device/console/web/src/logo.svg). Kept in step by the brand-mark test below. -->
  <path d="M32.5 17 H20 C16.9 17 15.5 19.2 15.5 22.5 C15.5 25.8 18 28 21.5 28 H26.5 C30 28 32.5 30.2 32.5 33.5 C32.5 36.8 31.1 39 28 39 H15.5" fill="none" stroke="currentColor" stroke-width="7" stroke-linecap="square" stroke-linejoin="round"/>
  <path d="M27.5 7.65 A5 5 0 0 1 37.5 7.65" fill="none" stroke="#e8590c" stroke-width="4.5" stroke-linecap="round"/>
</svg>"##;

/// The page's only inline JavaScript: the copy buttons. It moves text the server rendered into the
/// clipboard and decides nothing; everything that reads the device is Rust.
const COPY_SCRIPT: &str = r##"// The page is server-rendered; these buttons only copy text already in the document.
(function () {
  function legacyCopy(text) {
    const area = document.createElement("textarea");
    area.value = text;
    document.body.append(area);
    try {
      area.select();
      return document.execCommand("copy");
    } catch (_) {
      return false;
    } finally {
      area.remove();
    }
  }

  function copy(text) {
    if (navigator.clipboard && navigator.clipboard.writeText) {
      return navigator.clipboard.writeText(text).then(
        function () { return true; },
        function () { return legacyCopy(text); }
      );
    }
    return Promise.resolve(legacyCopy(text));
  }

  for (const button of document.querySelectorAll("[data-copy]")) {
    button.addEventListener("click", async function () {
      const source = document.getElementById(button.dataset.copy);
      if (!source) return;
      // Resolve feedback inside this button's own view: a document-wide lookup returned the
      // hidden sidebar span for the Machine button, so its feedback was never seen or announced.
      const scope = button.closest(".local-sidebar, .machine-details") || button.parentElement;
      const status = button.dataset.status
        ? scope?.querySelector(`[id="${button.dataset.status}"]`) || null
        : null;
      const copied = await copy(source.textContent).catch(function () { return false; });
      if (!copied) {
        source.hidden = false;
        const range = document.createRange();
        range.selectNodeContents(source);
        const selection = window.getSelection();
        if (selection) {
          selection.removeAllRanges();
          selection.addRange(range);
        }
        if (status && button.dataset.refused) status.textContent = button.dataset.refused;
        button.textContent = "Copy refused";
        setTimeout(function () { button.textContent = button.dataset.label; }, 1600);
        return;
      }
      if (status && button.dataset.copied) status.textContent = button.dataset.copied;
      button.textContent = "Copied";
      button.classList.add("copied");
      setTimeout(function () {
        button.textContent = button.dataset.label;
        button.classList.remove("copied");
      }, 1600);
    });
  }
})();"##;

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

/// The panel with no enrollment result: a plain read of the machine and optional Session selection.
pub(crate) fn page(
    facts: &PanelFacts,
    requested_session: Option<&str>,
    source_boot: &str,
) -> Markup {
    page_with_view(facts, requested_session, None, source_boot)
}

/// The same plain read with a server-selected first-class view (`?view=`).
pub(crate) fn page_with_view(
    facts: &PanelFacts,
    requested_session: Option<&str>,
    view: Option<&str>,
    source_boot: &str,
) -> Markup {
    render_with_view(facts, None, requested_session, view, source_boot)
}

/// The same page with the enrollment form's outcome inside Machine details.
///
/// A failed enrollment is not an error page: the operator still needs the workspace and the form, so
/// the banner is a variant of the page rather than a response that replaces it.
#[allow(dead_code)] // Kept as the stable render entry used by the render tests.
pub(crate) fn enroll_result(
    facts: &PanelFacts,
    outcome: EnrollOutcome,
    requested_session: Option<&str>,
    source_boot: &str,
) -> Markup {
    enroll_result_with_view(facts, outcome, requested_session, None, source_boot)
}

/// An enrollment outcome always lands on Machine, where the form lives.
pub(crate) fn enroll_result_with_view(
    facts: &PanelFacts,
    outcome: EnrollOutcome,
    requested_session: Option<&str>,
    view: Option<&str>,
    source_boot: &str,
) -> Markup {
    let view = if view.is_none() {
        Some("machine")
    } else {
        view
    };
    render_with_view(facts, Some(&outcome), requested_session, view, source_boot)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod final_view_tests;

/// A standalone answer page for a panel form action.
///
/// A form action is a browser navigation, so its answer is a page, not a JSON body: what
/// happened, the facts that matter, an optional next step and the way back to the panel. It
/// reuses the panel's document shell and style sheet so it reads as the same application.
pub(crate) fn action_page(
    title: &str,
    heading: &str,
    message: &str,
    next: Option<&str>,
    facts: &[(&str, String)],
    form: Option<Markup>,
    back_links: &[(&str, &str)],
) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                style { (PreEscaped(style_sheet())) }
            }
            body class="app local-workspace" {
                header class="topbar" {
                    a class="brand" href="/panel" {
                        (PreEscaped(BRAND_MARK))
                        span class="brand-name" { "Summrise" }
                    }
                }
                main id="content" tabindex="-1" class="action-page" {
                    section class="card" {
                        div class="card-body" {
                            p class="eyebrow" { "This machine" }
                            h1 { (heading) }
                            p class="lede" { (message) }
                            @if let Some(next) = next {
                                p class="hint" { (next) }
                            }
                            @if !facts.is_empty() {
                                dl class="action-facts" {
                                    @for (name, value) in facts {
                                        dt { (name) }
                                        dd { (value) }
                                    }
                                }
                            }
                            @if let Some(form) = form {
                                (form)
                            }
                            nav class="action-back" aria-label="Back to the panel" {
                                @for (href, label) in back_links {
                                    a class="button" href=(href) { (label) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The confirmation form: the same abort endpoint with the explicit yes, so the first press can
/// only ask and the second press is the one that ends the record.
pub(crate) fn abort_confirm_form(id: &str, panel_token: &str) -> Markup {
    html! {
        form class="action-form" method="post" action=(format!("/api/panel/txns/{id}/abort")) {
            input type="hidden" name="panel_token" value=(panel_token);
            input type="hidden" name="confirm" value="yes";
            button type="submit" class="button danger" { "Abort transaction" }
        }
    }
}

/// The answer page of a failed "Check for updates now": the reason, what the operator can do next,
/// and the way back to the Updates card.
pub(crate) fn update_error_page(reason: &str) -> Markup {
    action_page(
        "Summrise — update check",
        "The update check did not start",
        reason,
        Some("The scheduled checks still run. Retry from Updates, or check the update source in Machine details."),
        &[],
        None,
        &[("/panel#updates", "Back to Updates"), ("/panel", "Open the panel")],
    )
}

// Legacy Activity ledger fixtures: kept only for the gated renderer tests.
/// The shared Owner recovery form for the Activity ledger. A transaction is a
/// record, not an atomic operation: the button ends the record; it does not roll work back.
///
/// The form is one native POST and works without JavaScript: the endpoint answers a confirmation
/// page first, and only its explicit yes ends the record. Its destructive weight is carried by the
/// surface's `.txn-abort` styling, and the consequence sentence is bound to the button so a screen
/// reader announces what the action ends before it is pressed.
#[cfg(test)]
pub(crate) fn txn_abort_form(id: &str, panel_token: &str) -> Markup {
    let hint_id = format!("txn-abort-hint-{id}");
    html! {
        form method="post" action=(format!("/api/panel/txns/{id}/abort")) class="txn-abort" {
            input type="hidden" name="panel_token" value=(panel_token);
            p class="hint" id=(hint_id.clone()) { "Ends this working transaction record. It does not undo work already done." }
            button type="submit" aria-describedby=(hint_id) { "Abort transaction" }
        }
    }
}
