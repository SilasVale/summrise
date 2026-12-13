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

pub use error::ManifestError;
pub use manifest::{
    PluginManifest, MANIFEST_FILE, MAX_ID_BYTES, MAX_NAMESPACE_BYTES, MAX_NAME_CHARS,
    MAX_TOOL_BYTES,
};

/// The advertised name of one plugin tool: `<namespace>.<tool>`, with the tool's own charset checked.
///
/// The namespace is checked first so a caller with an unchecked manifest gets the field that is
/// actually wrong, not the segment that was derived from it.
pub fn tool_name(namespace: &str, tool: &str) -> Result<String, ManifestError> {
    if !valid_namespace(namespace) {
        return Err(ManifestError::Namespace {
            namespace: namespace.to_owned(),
        });
    }
    if !valid_tool(tool) {
        return Err(ManifestError::ToolName {
            tool: tool.to_owned(),
        });
    }
    Ok(format!("{namespace}.{tool}"))
}

/// The `id` rule: `[a-z0-9][a-z0-9._-]{2,63}`.
fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    (3..=MAX_ID_BYTES).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

/// The `namespace` rule: `[a-z][a-z0-9-]{1,31}`.
fn valid_namespace(value: &str) -> bool {
    let bytes = value.as_bytes();
    (2..=MAX_NAMESPACE_BYTES).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

/// The human name rule: 1–64 characters, any character.
fn valid_name(value: &str) -> bool {
    let chars = value.chars().count();
    (1..=MAX_NAME_CHARS).contains(&chars)
}

/// The version rule, semver-ish: exactly `x.y.z`, each component a number.
fn valid_version(value: &str) -> bool {
    let mut parts = value.split('.');
    let (Some(major), Some(minor), Some(patch), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [major, minor, patch]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The `cwd` rule: relative to the plugin's directory, and never climbing out of it.
fn valid_cwd(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    // `Path::is_absolute` answers for the host platform; the checks below also refuse the other
    // platform's rooted spelling, so a manifest written on Windows is refused on Unix for the same
    // reason it is refused on Windows.
    if std::path::Path::new(value).is_absolute()
        || value.starts_with('/')
        || value.starts_with('\\')
    {
        return false;
    }
    let bytes = value.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' {
        return false;
    }
    !value.split(['/', '\\']).any(|component| component == "..")
}

/// The `env` key rule: `[A-Za-z_][A-Za-z0-9_]*`.
fn valid_env_key(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|byte| matches!(byte, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

/// A plugin tool's own name: 1–64 bytes from `[A-Za-z0-9_.-]`.
fn valid_tool(value: &str) -> bool {
    (1..=MAX_TOOL_BYTES).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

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
