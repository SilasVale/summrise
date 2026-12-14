use super::super::*;
use super::helpers::*;

// The shared imports of the split suite: each re-export is the one place a group file gets a
// name from, so a group never reaches into a sibling's private scope.
pub(super) use axum::body::Body;
pub(super) use axum::http::{header, Request, StatusCode};
pub(super) use base64::Engine as _;
pub(super) use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
pub(super) use serde_json::{json, Value};
pub(super) use std::fs;
pub(super) use std::path::PathBuf;
pub(super) use std::sync::atomic::{AtomicU64, Ordering};
pub(super) use std::sync::Arc;
pub(super) use summrise_core::{TxnState, CAPABILITIES};
pub(super) use tokio::net::TcpListener;
pub(super) use tower::ServiceExt;

// The PTY tests are Unix (or Linux) only, and they are the only users of these on Windows.
#[cfg(unix)]
pub(super) use std::time::{Duration, Instant};

pub(super) use crate::capabilities::browser;
pub(super) use crate::capabilities::forward::ForwardState;
pub(super) use crate::capabilities::terminal;
pub(super) use crate::config::Config;
pub(super) use crate::store::Store;
pub(super) use crate::test_support::TempDir;

mod client;
mod server;
mod txn;

pub(super) use client::*;
pub(super) use server::*;
pub(super) use txn::*;
