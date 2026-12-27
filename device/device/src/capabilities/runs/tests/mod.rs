//! The runs capability's test suite, one module per group, with the fixtures every group shares.
//!
//! The parent declares this file with `#[cfg(test)] mod tests;`, so `super` here is the runs
//! module itself.

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use super::*;
#[cfg(unix)]
use crate::test_support::TempDir;

/// A data directory, a files root and a registry over both.
#[cfg(unix)]
fn fixture(label: &str) -> (TempDir, PathBuf, PathBuf, Runs) {
    let dir = TempDir::new(label);
    let data = dir.join("data");
    let root = dir.join("root");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    fs::create_dir_all(&root).expect("the files root is creatable");
    let runs = Runs::new(&data, &root);
    (dir, data, root, runs)
}

/// An argv request with the defaults.
#[cfg(unix)]
fn argv(command: &str, args: &[&str]) -> ExecRequest {
    ExecRequest {
        command: command.to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        ..ExecRequest::default()
    }
}

mod cancel;
mod history_reads;
mod remaining;
mod windows_tree;
