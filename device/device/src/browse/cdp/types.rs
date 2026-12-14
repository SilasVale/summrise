//! The CDP message types the browse broker passes around.
//!
//! A pure move from `browse/cdp.rs`: [`AxNode`] is one accessibility node with
//! its stable reference, [`AxBox`] its CSS-pixel rectangle, [`EvalValue`] a
//! JavaScript evaluation result, and [`NavigateResult`] what `Page.navigate`
//! reported. The parent re-exports all four, so their paths are unchanged.

use serde_json::Value;

/// One node of an accessibility snapshot. `reference` is the stable `r<backendNodeId>` handle the
/// click/type endpoints take; `box_` is filled when Chrome (or a test double) reports one.
#[derive(Clone, Debug, PartialEq)]
pub struct AxNode {
    pub role: String,
    pub name: String,
    pub value: Option<String>,
    pub reference: String,
    pub box_: Option<AxBox>,
}

/// A CSS-pixel rectangle used to turn an a11y reference into a real mouse event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl AxBox {
    /// The point `Input.dispatchMouseEvent` receives.
    pub fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// The value and JavaScript type a `Runtime.evaluate` produced.
#[derive(Clone, Debug, PartialEq)]
pub struct EvalValue {
    pub value: Value,
    pub kind: String,
}

/// What `Page.navigate` reported. A page that turns into a download is a refusal, not a success.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavigateResult {
    pub error: Option<String>,
    pub download: bool,
}

impl NavigateResult {
    /// Production callers in `broker.rs` inspect `download`/`error` directly; this helper is
    /// only used by the CDP client tests, so keep it out of the non-test binary build.
    #[cfg(test)]
    pub fn refused(&self) -> bool {
        self.download || self.error.as_deref().is_some_and(|text| !text.is_empty())
    }
}
