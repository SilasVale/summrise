//! The plugin manifest (design §8.2): one directory, one `plugin.json`, and the rules a typo cannot
//! slip past.
//!
//! A plugin is an MCP server the operator installed by path. The manifest names it, says how to run
//! it, and is the only thing the device trusts before it starts a child. Validation is a pure
//! function here — no filesystem, no process, no clock — so every rule in the spec's table is proven
//! on the build machine. Resolving `command[0]`, canonicalising the directory and refusing a
//! namespace that a built-in capability already owns are the host's job ([`crate::registry`] is the
//! authority for that last one), because they need the world.
//!
//! Unknown keys are refused rather than ignored: in a manifest, an unknown key is almost always a
//! misspelled one, and a plugin that silently ignored it would run with a default the author did not
//! write.

mod error;
mod manifest;
mod validate;

pub use error::ManifestError;
pub use manifest::{
    PluginManifest, MANIFEST_FILE, MAX_ID_BYTES, MAX_NAMESPACE_BYTES, MAX_NAME_CHARS,
    MAX_TOOL_BYTES,
};
pub use validate::tool_name;

#[cfg(test)]
mod tests {
    use super::*;

    /// The spec's reference manifest (§8.2), as an author would write it.
    pub(crate) const HELLO: &str = r#"{
      "id": "com.example.hello",
      "namespace": "hello",
      "name": "Hello",
      "version": "0.1.0",
      "description": "Two friendly tools, and the reference for writing a plugin.",
      "command": ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "plugin.ps1"],
      "cwd": ".",
      "env": { "HELLO_GREETING": "hi" },
      "transport": "stdio"
    }"#;

    pub(crate) fn parsed(text: &str) -> PluginManifest {
        PluginManifest::parse(text).expect("the manifest is JSON")
    }

    pub(crate) fn with_capabilities(value: &str) -> String {
        let (prefix, _) = HELLO
            .rsplit_once('}')
            .expect("the manifest has a closing brace");
        format!("{prefix},\n      \"capabilities\": {value}\n    }}")
    }

    #[test]
    fn the_reference_manifest_parses_and_checks() {
        let manifest = parsed(HELLO);
        manifest.check().expect("the reference manifest is valid");

        assert_eq!(manifest.id, "com.example.hello");
        assert_eq!(manifest.namespace, "hello");
        assert_eq!(manifest.name, "Hello");
        assert_eq!(manifest.version, "0.1.0");
        assert_eq!(
            manifest.description.as_deref(),
            Some("Two friendly tools, and the reference for writing a plugin.")
        );
        assert_eq!(
            manifest.command,
            [
                "powershell",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                "plugin.ps1"
            ]
        );
        assert_eq!(manifest.cwd.as_deref(), Some("."));
        assert_eq!(manifest.env["HELLO_GREETING"], "hi");
        assert_eq!(manifest.transport.as_deref(), Some("stdio"));
        assert!(manifest.capabilities.is_empty());
    }

    #[test]
    fn an_absent_capability_field_does_not_change_serialization() {
        let manifest = parsed(HELLO);
        let value = serde_json::to_value(&manifest).expect("a manifest can be encoded");
        assert!(value.get("capabilities").is_none(), "{value}");
    }

    #[test]
    fn ssh_exec_is_an_accepted_plugin_capability() {
        let manifest = parsed(&with_capabilities(r#"["ssh.exec"]"#));
        manifest
            .check()
            .expect("ssh.exec is the only v1 plugin capability");
        assert_eq!(manifest.capabilities, ["ssh.exec"]);
    }

    #[test]
    fn the_optional_fields_default_to_their_absence() {
        let manifest = parsed(
            r#"{
              "id": "com.example.min",
              "namespace": "min",
              "name": "Min",
              "version": "1.2.3",
              "command": ["plugin"]
            }"#,
        );
        manifest.check().expect("the minimal manifest is valid");
        assert_eq!(manifest.description, None);
        assert_eq!(manifest.cwd, None);
        assert!(manifest.env.is_empty());
        assert_eq!(manifest.transport, None);
        assert!(manifest.capabilities.is_empty());
    }
}
