//! The device's own panel vocabulary: the facts the panel APIs print and the standalone action
//! pages their form endpoints answer with.
//!
//! The rendered panel page retired in panel-retirement S4; the React page at the device-local
//! mount is the local surface. What stays here is what a surviving HTTP handler still calls: the
//! `PanelFacts` vocabulary, the shared style sheet, and the abort/update answer pages.

use chrono::{Local, TimeZone};

mod actions;
mod facts;
mod style;

pub(crate) use self::facts::{
    holder_label, token_facts, PanelFacts, SessionFacts, TxnFact, TIMELINE_LINES,
};

pub(crate) use self::style::style_sheet;

pub(crate) use self::actions::{abort_confirm_form, action_page, update_error_page};

/// The instant in this machine's timezone, or `None` when it is not a representable local time.
///
/// The page renderer owned the drawing, but the workspace projection reads the same clock, so the
/// helper lives at the module root rather than inside the retired view (panel-retirement S4).
pub(crate) fn local_at(milliseconds: u64) -> Option<chrono::DateTime<Local>> {
    let milliseconds = i64::try_from(milliseconds).ok()?;
    Local.timestamp_millis_opt(milliseconds).single()
}

/// The brand mark, the same SVG every surface of the product shows. It is markup, not data.
const BRAND_MARK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 48 48" aria-hidden="true" focusable="false">
  <!-- Summrise brand mark (R48 pick N3b, 2026-12-10): filled squared S + sun arc over the top
       terminal. Inline master A: S follows currentColor (ink on light, white on dark);
       sun arc stays fixed #e8590c. File/img surfaces carry baked tile master B instead
       (device/console-page/web/src/logo.svg). Kept in step by the brand-mark test below. -->
  <path d="M32.5 17 H20 C16.9 17 15.5 19.2 15.5 22.5 C15.5 25.8 18 28 21.5 28 H26.5 C30 28 32.5 30.2 32.5 33.5 C32.5 36.8 31.1 39 28 39 H15.5" fill="none" stroke="currentColor" stroke-width="7" stroke-linecap="square" stroke-linejoin="round"/>
  <path d="M27.5 7.65 A5 5 0 0 1 37.5 7.65" fill="none" stroke="#e8590c" stroke-width="4.5" stroke-linecap="round"/>
</svg>"##;
