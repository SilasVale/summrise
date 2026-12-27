//! The Windows calls the safe crates cannot make.
//!
//! The device app and the launcher are `#![forbid(unsafe_code)]`. That is the right rule for the
//! code that decides what a grant permits, but three questions a device must answer — "what is
//! running on this machine", "end that process", and "make sure this child cannot outlive me" —
//! have no safe Rust answer without a dependency this project does not want to carry. This crate is
//! the small unsafe surface, with the error mapped to `io::Error` so the caller never sees a `BOOL`.
//!
//! Memory comes from `K32GetProcessMemoryInfo`'s working-set figure. A process this crate cannot
//! open (a protected process, or one that exited between the snapshot and the open) reports `0`
//! rather than failing the list: "I could not read its memory" and "it uses none" are different
//! facts, but a list that refuses to render because one process is protected is useless.
//!
//! The ownership call is [`KillOnCloseJob`]: a Job Object the kernel empties when the app's last
//! handle to it closes, including when the app is terminated without running a destructor.

#![cfg(windows)]
#![allow(unsafe_code)]
// Every unsafe block below documents the Win32 invariant it relies on; keep it that way.
#![deny(clippy::undocumented_unsafe_blocks)]

mod host;
mod job;
mod process;
mod screen;
mod text;

pub use host::{
    cpu_percent, host_facts, session_of_process, HostFacts, Session, Volume, CPU_SAMPLE_MS,
};
pub use job::{KillOnCloseJob, MemoryLimitedJob};
pub use process::{processes, resume_suspended_process, terminate, Process};
pub use screen::{
    attach_input_desktop, capture_primary_screen, current_thread_desktop_name, input_desktop_name,
    process_window_station_name, InputDesktop, Screen,
};
pub use text::{
    console_output_code_page, decode_code_page, decode_console_output, incomplete_tail,
};

#[cfg(test)]
mod tests;
