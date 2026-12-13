//! The shared fixtures: a temp-dir host builder, registry rows and the scripted SSH plugin.

use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;
use serde_json::Value;
use summrise_core::plugins::MANIFEST_FILE;

use super::super::*;
use crate::test_support::plugin_dir;
use crate::test_support::ScriptedLauncher;
use crate::test_support::TempDir;

pub(super) const WAIT: Duration = Duration::from_secs(10);

pub(super) async fn is_state(host: &PluginHost, namespace: &str, wanted: PluginState) -> bool {
    host.status(namespace)
        .is_some_and(|status| status.state == wanted)
}

/// The registry row a plugin directory would have been given: its manifest, its canonical path.
pub(super) fn record_for(source: &Path) -> Value {
    let text = fs::read_to_string(source.join(MANIFEST_FILE)).expect("the manifest is readable");
    let manifest: Value = serde_json::from_str(&text).expect("the manifest is JSON");
    json!({
        "manifest": manifest,
        "path": source.display().to_string(),
        "installed_at_ms": 0
    })
}

/// Write the registry file by hand, before the host reads it: the hand-edited / older-build case.
pub(super) fn write_registry(dir: &TempDir, records: Vec<Value>) {
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    fs::write(
        data.join("plugins.json"),
        json!({ "version": 1, "plugins": records }).to_string(),
    )
    .expect("the registry is written");
}

pub(super) fn host_with(
    dir: &TempDir,
    launcher: Arc<ScriptedLauncher>,
    options: Options,
) -> PluginHost {
    PluginHost::with_launcher(&dir.join("data"), launcher, options)
}

pub(super) fn ssh_plugin_dir(dir: &TempDir, namespace: &str) -> PathBuf {
    let source = plugin_dir(dir, namespace);
    let path = source.join(MANIFEST_FILE);
    let mut manifest: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    manifest["capabilities"] = json!(["ssh.exec"]);
    fs::write(path, manifest.to_string()).unwrap();
    source
}

pub(super) fn write_ssh_profiles(dir: &TempDir) {
    let data = dir.join("data");
    fs::create_dir_all(&data).unwrap();
    let command = std::env::current_exe().unwrap().display().to_string();
    let document = json!({
        "version": 1,
        "profiles": [{
            "id": "work-build",
            "host": "10.10.61.83",
            "port": 22122,
            "user": "zhengsaisi",
            "key_path": "/home/operator/.ssh/work-build",
            "host_key": "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "grants": [{
                "plugin_id": "com.example.kiln",
                "allowed_executables": [command],
                "read_only_prefixes": [[command, "--json", "projects", "list"]],
                "destructive_prefixes": [[command, "--json", "build", "start"]]
            }]
        }]
    });
    let path = data.join("ssh-profiles.json");
    fs::write(&path, document.to_string()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    #[cfg(windows)]
    summrise_winsec::protect_file(&path).unwrap();
}

pub(super) fn recorded_broker_host(
    dir: &TempDir,
    launcher: Arc<ScriptedLauncher>,
    options: Options,
) -> Arc<PluginHost> {
    write_ssh_profiles(dir);
    let source = ssh_plugin_dir(dir, "kiln");
    write_registry(dir, vec![record_for(&source)]);
    Arc::new(host_with(dir, launcher, options))
}
