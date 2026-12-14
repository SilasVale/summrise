//! The update module's tests, one file per cluster.

use super::*;

use std::path::PathBuf;

use summrise_launch::{
    parse_swap_request, verify_signature as launcher_verify, Sidecar as LauncherSidecar,
    SwapRequestState,
};

use crate::test_support::TempDir;
use crate::update::fixtures::{manifest_for, signing_key};

mod browser_pack;
mod handoff;
mod release;
mod swap;

/// An install whose launcher owns `<install>/current.txt`: the versioned layout.
fn pointer_install(dir: &TempDir, current: &str) -> PathBuf {
    let install = dir.join("install");
    fs::create_dir_all(&install).expect("the install directory is creatable");
    fs::write(install.join("current.txt"), format!("{current}\n"))
        .expect("the pointer is writable");
    install
}

/// A launcher that records the call it was asked to run.
#[derive(Default)]
struct RecordingLauncher {
    calls: std::cell::RefCell<Vec<LauncherCall>>,
}

impl Launcher for RecordingLauncher {
    fn perform(&self, call: &LauncherCall) -> Result<(), StageError> {
        self.calls.borrow_mut().push(call.clone());
        Ok(())
    }
}
