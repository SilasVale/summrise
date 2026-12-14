//! The plugin manifest itself: its fields, the limits they obey, and the rules it must pass.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::validate::{
    valid_cwd, valid_env_key, valid_id, valid_name, valid_namespace, valid_version,
};
use super::ManifestError;

/// The manifest file's name, inside the plugin's directory.
pub const MANIFEST_FILE: &str = "plugin.json";

/// The longest `id`, in bytes; the shortest is three.
pub const MAX_ID_BYTES: usize = 64;
/// The longest `namespace`, in bytes; the shortest is two.
pub const MAX_NAMESPACE_BYTES: usize = 32;
/// The longest human `name`, in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// The longest one plugin tool name, before its namespace is prefixed, in bytes.
pub const MAX_TOOL_BYTES: usize = 64;

/// One `plugin.json`, as the device reads it.
///
/// Field order is the order in this document and the order the host persists it in; it is not a wire
/// contract of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// A stable id, unique on the device, e.g. `com.example.hello`.
    pub id: String,
    /// The prefix every tool this plugin exposes is advertised under.
    pub namespace: String,
    /// The human name a page shows.
    pub name: String,
    /// The plugin's version, `x.y.z`.
    pub version: String,
    /// One sentence on what the plugin adds.
    #[serde(default)]
    pub description: Option<String>,
    /// The argv to start: `command[0]` is the executable, the rest are arguments.
    pub command: Vec<String>,
    /// The working directory, relative to the plugin's directory. Defaults to the directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Extra environment variables, added to the inherited environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// The transport; only `stdio` exists in v1, and an absent value means `stdio`.
    #[serde(default)]
    pub transport: Option<String>,
    /// Optional plugin capabilities; an absent list preserves existing manifests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

impl PluginManifest {
    /// Parse one `plugin.json` document.
    ///
    /// This is serde and nothing else: [`Self::check`] is the rules, so a caller can test a manifest
    /// it built in code the same way it tests one it read. Unknown keys are refused here, because
    /// only the derived decoder knows the allowed set.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        serde_json::from_str(text).map_err(|error| ManifestError::Malformed {
            detail: error.to_string(),
        })
    }

    /// Check every rule that does not need the filesystem or the registry.
    pub fn check(&self) -> Result<(), ManifestError> {
        if !valid_id(&self.id) {
            return Err(ManifestError::Id {
                id: self.id.clone(),
            });
        }
        if !valid_namespace(&self.namespace) {
            return Err(ManifestError::Namespace {
                namespace: self.namespace.clone(),
            });
        }
        if !valid_name(&self.name) {
            return Err(ManifestError::Name {
                name: self.name.clone(),
            });
        }
        if !valid_version(&self.version) {
            return Err(ManifestError::Version {
                version: self.version.clone(),
            });
        }
        if self.command.is_empty() {
            return Err(ManifestError::EmptyCommand);
        }
        if self.command[0].is_empty() {
            return Err(ManifestError::CommandExecutable);
        }
        if let Some(cwd) = &self.cwd {
            if !valid_cwd(cwd) {
                return Err(ManifestError::Cwd { cwd: cwd.clone() });
            }
        }
        if let Some(transport) = &self.transport {
            if transport != "stdio" {
                return Err(ManifestError::Transport {
                    transport: transport.clone(),
                });
            }
        }
        let mut capabilities = BTreeSet::new();
        for name in &self.capabilities {
            let capability = crate::capabilities::plugins::PluginCapability::parse(name)?;
            if !capabilities.insert(capability) {
                return Err(ManifestError::DuplicateCapability {
                    capability: name.clone(),
                });
            }
        }
        for key in self.env.keys() {
            if !valid_env_key(key) {
                return Err(ManifestError::EnvKey { key: key.clone() });
            }
        }
        Ok(())
    }
}
