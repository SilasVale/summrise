//! The device's own panel, rendered in Rust.
//!
//! The page is a function of [`PanelFacts`]: the HTTP handler reads every fact once, then renders
//! it, so a browser reload is a fresh read and an enrollment is a plain form POST followed by a
//! redirect. Browser scripts render terminal bytes and copy text already present in the document.

use chrono::{Local, TimeZone};
use maud::Markup;

#[cfg(test)]
use crate::panel_workspace;

mod facts;
mod style;
mod view;

use self::view::render_with_view;
pub(crate) use self::view::call_pairs;

#[cfg(test)]
use self::view::{diagnostics, final_view};

pub(crate) use self::facts::{
    holder_label, token_facts, EnrollOutcome, PanelFacts, SessionFacts, TxnFact, TIMELINE_LINES,
};

pub(crate) use self::style::style_sheet;

#[cfg(test)]
pub(crate) use self::style::{
    COMPONENTS, FINAL_P1, FINAL_PHONE_APP_BAR, FINAL_S5, MACOS_V2, MACOS_V2_LAYOUT, OPS_PARITY,
    S5_DEVICE, S5_DEVICE_COMPONENTS,
};

/// The instant in this machine's timezone, or `None` when it is not a representable local time.
///
/// The page renderer owns the drawing, but the workspace projection reads the same clock, so the
/// helper lives at the module root rather than inside the retiring view (panel-retirement S4).
pub(crate) fn local_at(milliseconds: u64) -> Option<chrono::DateTime<Local>> {
    let milliseconds = i64::try_from(milliseconds).ok()?;
    Local.timestamp_millis_opt(milliseconds).single()
}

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

mod actions;

#[cfg(test)]
pub(crate) use self::actions::txn_abort_form;
pub(crate) use self::actions::{abort_confirm_form, action_page, update_error_page};
