//! The capability declarations: one module per capability, and nothing else in it.
//!
//! A capability's tools, their schemas and its manual entry live here, in `core`, because the
//! registry is read by parties that never link the device (the console's grant form, the plugin
//! host's name checks, the launcher's expectations). The implementation lives in the device's
//! `capabilities::<name>` module; this module is the declaration it implements.
//!
//! **One capability, one module.** Adding a tool means adding it to the capability's declaration and
//! its implementation — not to a shared table, a schema match and a dispatch match.

pub mod browser;
pub mod files;
pub mod forward;
pub mod host;
pub mod journal;
pub mod loops;
pub mod memory;
pub mod monitor;
pub mod plugins;
pub mod records;
pub mod runs;
pub mod screen;
pub mod state;
pub mod system;
pub mod task;
pub mod terminal;
pub mod txn;

/// Default page for AI tool outputs that are capped (`files.read`, `runs.exec`, `terminal.read`,
/// `browser.eval`), in bytes of output.
pub const OUTPUT_CAP_BYTES: usize = 64 * 1024;
/// The largest page an explicit output request may ask for, in bytes of output.
pub const OUTPUT_MAX_BYTES: usize = 1024 * 1024;
/// Default AI-facing image cap, in bytes of encoded PNG. The contract ceiling is ≤1 MiB; the
/// default is 512 KiB so the base64 image block (~683 KiB) still fits a 1 MiB group MCP frame.
pub const IMAGE_CAP_BYTES: usize = 512 * 1024;
/// Full-opt-in AI-facing image cap, in bytes of encoded PNG (the browser capture ceiling).
pub const IMAGE_FULL_BYTES: usize = 8 * 1024 * 1024;
/// Default longest side of an AI-facing image, in pixels.
pub const IMAGE_CAP_SIDE: u32 = 1280;
/// Full-opt-in longest side of an AI-facing image, in pixels.
pub const IMAGE_FULL_SIDE: u32 = 4096;

/// The capabilities whose declarations live here, in registry order.
pub const DECLARED: &[&crate::registry::Capability] = &[
    &files::CAPABILITY,
    &memory::CAPABILITY,
    &records::CAPABILITY,
    &loops::CAPABILITY,
    &terminal::CAPABILITY,
    &browser::CAPABILITY,
    &monitor::CAPABILITY,
    &runs::CAPABILITY,
    &system::CAPABILITY,
    &host::CAPABILITY,
    &screen::CAPABILITY,
    &forward::CAPABILITY,
    &state::CAPABILITY,
    &journal::CAPABILITY,
    &plugins::CAPABILITY,
    &txn::CAPABILITY,
    &task::CAPABILITY,
];
