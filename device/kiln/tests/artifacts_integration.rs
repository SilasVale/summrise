//! Integration guard: no success record without a durable artifact manifest.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use summrise_kiln::build::start_build;
use summrise_kiln::jobs::{JobState, JobStore};
use summrise_kiln::WorkConfig;

static NEXT: AtomicU64 = AtomicU64::new(0);
const VALID_PREFLIGHT: &str = r#"{"ok":true,"checks":[{"id":"toolchain","status":"pass","message":"ok","next_action":null}],"drift":{"status":"clean","summary":"ok"}}"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "kiln-artifact-it-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn success_is_not_recorded_before_manifest_is_durable() {
    let temp = TempDir::new("gate");
    let root = temp.0.join("project");
    fs::create_dir_all(root.join("out")).unwrap();
    let preflight = "#!/bin/sh\nprintf '%s\\n' '".to_owned() + VALID_PREFLIGHT + "'\n";
    fs::write(root.join("preflight.sh"), preflight).unwrap();
    fs::write(
        root.join("build.sh"),
        "#!/bin/sh\nprintf '%s\\n' '{\"event\":\"started\"}'\nprintf '%s\\n' '{\"event\":\"finished\",\"ok\":true}'\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["preflight.sh", "build.sh"] {
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
    }

    let value = json!({
        "version": 1,
        "projects": {
            "alpha": {
                "root": root.to_string_lossy(),
                "preflight_script": "preflight.sh",
                "build_script": "build.sh",
                "package_mode": false,
                "allowed_packages": [],
                "artifact_globs": ["out/*.missing"],
                "env_file": null,
                "allow_empty_artifacts": false
            }
        }
    });
    std::env::set_var("KILN_SUPERVISOR_BIN", env!("CARGO_BIN_EXE_kiln"));
    let config = WorkConfig::from_value(value).unwrap();
    let store = JobStore::open(temp.0.join("state")).unwrap();
    let record = start_build(&store, &config, "alpha", None, None, "req-gate").unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    let state = loop {
        let current = store.get(&record.job_id).unwrap().unwrap().state;
        if current.is_terminal() || Instant::now() >= deadline {
            break current;
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert_ne!(
        state,
        JobState::Succeeded,
        "success recorded without manifest"
    );
    assert!(matches!(state, JobState::Failed | JobState::Unknown));
}
