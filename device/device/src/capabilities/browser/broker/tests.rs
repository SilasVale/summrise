//! The broker adapter tests, moved out of `broker.rs` as a pure move.

use super::super::*;
use super::client::*;
use super::supervisor::*;

mod client;
mod fixtures;
mod sessions;
mod supervisor;
