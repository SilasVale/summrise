//! The manifest's refusal vocabulary: one variant per rule, and the sentence a caller shows.

use std::fmt;

use super::{MANIFEST_FILE, MAX_NAME_CHARS, MAX_TOOL_BYTES};

/// Why a manifest was refused. Each variant is one rule, and [`fmt::Display`] is the sentence a
/// caller shows: it names the field, never only "invalid manifest".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    /// The document is not JSON, has an unknown key, or is missing a required one.
    Malformed {
        /// serde's sentence, which names the offending key.
        detail: String,
    },
    /// `id` does not match `[a-z0-9][a-z0-9._-]{2,63}`.
    Id {
        /// The value as written.
        id: String,
    },
    /// `namespace` does not match `[a-z][a-z0-9-]{1,31}`.
    Namespace {
        /// The value as written.
        namespace: String,
    },
    /// `name` is empty or longer than 64 characters.
    Name {
        /// The value as written.
        name: String,
    },
    /// `version` is not `x.y.z`.
    Version {
        /// The value as written.
        version: String,
    },
    /// `command` is an empty array.
    EmptyCommand,
    /// `command[0]` is the empty string.
    CommandExecutable,
    /// `cwd` is absolute, rooted, drive-relative, or contains `..`.
    Cwd {
        /// The value as written.
        cwd: String,
    },
    /// `transport` is present and is not `stdio`.
    Transport {
        /// The value as written.
        transport: String,
    },
    /// A plugin capability is unknown or empty.
    Capability {
        /// The value as written.
        capability: String,
    },
    /// A plugin capability is declared more than once.
    DuplicateCapability {
        /// The duplicated value as written.
        capability: String,
    },
    /// An `env` key is not `[A-Za-z_][A-Za-z0-9_]*`.
    EnvKey {
        /// The key as written.
        key: String,
    },
    /// A plugin tool name is empty, longer than 64 bytes, or outside `[A-Za-z0-9_.-]`.
    ToolName {
        /// The tool name as written.
        tool: String,
    },
}

impl ManifestError {
    /// The manifest key the error is about.
    ///
    /// A caller that has to show "{field}: {reason}" (the console's inspect sheet does) can name the
    /// field without matching on the variant; the display already leads with it.
    pub fn field(&self) -> &'static str {
        match self {
            ManifestError::Malformed { .. } => MANIFEST_FILE,
            ManifestError::Id { .. } => "id",
            ManifestError::Namespace { .. } => "namespace",
            ManifestError::Name { .. } => "name",
            ManifestError::Version { .. } => "version",
            ManifestError::EmptyCommand | ManifestError::CommandExecutable => "command",
            ManifestError::Cwd { .. } => "cwd",
            ManifestError::Transport { .. } => "transport",
            ManifestError::Capability { .. } | ManifestError::DuplicateCapability { .. } => {
                "capabilities"
            }
            ManifestError::EnvKey { .. } => "env",
            ManifestError::ToolName { .. } => "tool",
        }
    }

    /// The reason, without the field prefix: `{field}: {reason}` is the whole sentence.
    pub fn reason(&self) -> String {
        match self {
            ManifestError::Malformed { detail } => detail.clone(),
            ManifestError::Id { id } => {
                format!("value {id:?} must match [a-z0-9][a-z0-9._-]{{2,63}}")
            }
            ManifestError::Namespace { namespace } => {
                format!("value {namespace:?} must match [a-z][a-z0-9-]{{1,31}}")
            }
            ManifestError::Name { name } => {
                format!("value {name:?} must be 1 to {MAX_NAME_CHARS} characters")
            }
            ManifestError::Version { version } => {
                format!("value {version:?} must be x.y.z")
            }
            ManifestError::EmptyCommand => "must name an executable to run".to_owned(),
            ManifestError::CommandExecutable => {
                "the executable (command[0]) must not be empty".to_owned()
            }
            ManifestError::Cwd { cwd } => format!(
                "value {cwd:?} must be relative to the plugin directory and must not use '..'"
            ),
            ManifestError::Transport { transport } => {
                format!("value {transport:?} is not supported; the only transport is \"stdio\"")
            }
            ManifestError::Capability { capability } => {
                format!("value {capability:?} is not supported; the only plugin capability is \"ssh.exec\"")
            }
            ManifestError::DuplicateCapability { .. } => {
                "a plugin capability must not be declared more than once".to_owned()
            }
            ManifestError::EnvKey { key } => {
                format!("key {key:?} must match [A-Za-z_][A-Za-z0-9_]*")
            }
            ManifestError::ToolName { tool } => {
                format!("name {tool:?} must be 1 to {MAX_TOOL_BYTES} bytes from [A-Za-z0-9_.-]")
            }
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field(), self.reason())
    }
}

impl std::error::Error for ManifestError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{tests::*, tool_name, PluginManifest};

    #[test]
    fn unknown_or_empty_plugin_capabilities_are_refused() {
        for value in [r#"["files.write"]"#, r#"[""]"#] {
            let manifest = parsed(&with_capabilities(value));
            let error = manifest
                .check()
                .expect_err("only ssh.exec is accepted, and names are non-empty");
            assert_eq!(error.field(), "capabilities", "{error}");
        }
    }
    #[test]
    fn duplicate_plugin_capabilities_are_refused() {
        let manifest = parsed(&with_capabilities(r#"["ssh.exec", "ssh.exec"]"#));
        let error = manifest
            .check()
            .expect_err("declaring one capability twice is a typo");
        assert_eq!(error.field(), "capabilities", "{error}");
    }
    #[test]
    fn non_string_plugin_capabilities_are_refused() {
        for value in ["null", "[1]", "[{}]", r#"["ssh.exec", 1]"#] {
            let error = PluginManifest::parse(&with_capabilities(value))
                .expect_err("capabilities is a list of strings");
            assert!(
                matches!(error, ManifestError::Malformed { .. }),
                "{error:?}"
            );
        }
    }
    #[test]
    fn an_unknown_key_is_a_typo_and_is_refused() {
        let error = PluginManifest::parse(
            r#"{
              "id": "com.example.hello",
              "namespace": "hello",
              "name": "Hello",
              "version": "0.1.0",
              "command": ["plugin"],
              "comand": ["plugin"]
            }"#,
        )
        .expect_err("an unknown key is not a silent default");

        assert!(
            matches!(error, ManifestError::Malformed { .. }),
            "{error:?}"
        );
        let sentence = error.to_string();
        assert!(sentence.contains("unknown field"), "{sentence}");
        assert!(sentence.contains("comand"), "{sentence}");
    }
    #[test]
    fn a_missing_required_field_names_it() {
        let error = PluginManifest::parse(
            r#"{
              "id": "com.example.hello",
              "name": "Hello",
              "version": "0.1.0",
              "command": ["plugin"]
            }"#,
        )
        .expect_err("a required field is missing");
        assert!(error.to_string().contains("namespace"), "{error}");
    }
    #[test]
    fn an_invalid_id_is_refused() {
        for id in ["", "ab", "Abc", "com example", "-hello", "com/example"] {
            let mut manifest = parsed(HELLO);
            manifest.id = id.to_owned();
            assert!(
                matches!(manifest.check(), Err(ManifestError::Id { .. })),
                "{id:?}"
            );
        }
        for id in ["abc", "a.b-c_d", "0hello", &"a".repeat(64)] {
            let mut manifest = parsed(HELLO);
            manifest.id = id.to_owned();
            manifest
                .check()
                .unwrap_or_else(|error| panic!("{id:?}: {error}"));
        }
        let mut manifest = parsed(HELLO);
        manifest.id = "a".repeat(65);
        assert!(matches!(manifest.check(), Err(ManifestError::Id { .. })));
    }
    #[test]
    fn a_namespace_with_an_uppercase_letter_or_underscore_is_refused() {
        for namespace in ["Hello", "hel_lo", "h", "1hello", "hello!", &"a".repeat(33)] {
            let mut manifest = parsed(HELLO);
            manifest.namespace = namespace.to_owned();
            let error = manifest.check().expect_err(namespace);
            assert!(
                matches!(error, ManifestError::Namespace { .. }),
                "{error:?}"
            );
            assert!(error.to_string().contains("namespace"), "{error}");
        }
        for namespace in ["hello", "h1", "hello-world", &"a".repeat(32)] {
            let mut manifest = parsed(HELLO);
            manifest.namespace = namespace.to_owned();
            manifest
                .check()
                .unwrap_or_else(|error| panic!("{namespace:?}: {error}"));
        }
    }
    #[test]
    fn an_empty_or_long_human_name_is_refused() {
        for name in ["", &"n".repeat(65)] {
            let mut manifest = parsed(HELLO);
            manifest.name = name.to_owned();
            assert!(matches!(manifest.check(), Err(ManifestError::Name { .. })));
        }
        let mut manifest = parsed(HELLO);
        manifest.name = "n".repeat(64);
        manifest
            .check()
            .expect("64 characters is the cap, not the first refusal");
    }
    #[test]
    fn a_version_that_is_not_x_y_z_is_refused() {
        for version in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1..3", "v1.2.3"] {
            let mut manifest = parsed(HELLO);
            manifest.version = version.to_owned();
            assert!(
                matches!(manifest.check(), Err(ManifestError::Version { .. })),
                "{version:?}"
            );
        }
        let mut manifest = parsed(HELLO);
        manifest.version = "10.20.30".to_owned();
        manifest
            .check()
            .expect("three numeric components are a version");
    }
    #[test]
    fn an_empty_command_is_refused() {
        let mut manifest = parsed(HELLO);
        manifest.command = Vec::new();
        let error = manifest.check().expect_err("nothing to run");
        assert!(matches!(error, ManifestError::EmptyCommand), "{error:?}");
        assert!(error.to_string().contains("command"), "{error}");
    }
    #[test]
    fn an_empty_executable_is_refused() {
        let mut manifest = parsed(HELLO);
        manifest.command = vec![String::new(), "arg".to_owned()];
        let error = manifest.check().expect_err("nothing to run");
        assert!(
            matches!(error, ManifestError::CommandExecutable),
            "{error:?}"
        );
        assert!(error.to_string().contains("command"), "{error}");
    }
    #[test]
    fn a_cwd_that_leaves_the_plugin_directory_is_refused() {
        for cwd in [
            "..",
            "../x",
            "sub/../x",
            "sub\\..\\x",
            "/tmp",
            "\\rooted",
            "C:\\plugin",
            "C:plugin",
        ] {
            let mut manifest = parsed(HELLO);
            manifest.cwd = Some(cwd.to_owned());
            let error = manifest.check().expect_err(cwd);
            assert!(
                matches!(error, ManifestError::Cwd { .. }),
                "{cwd:?} {error:?}"
            );
            assert!(error.to_string().contains("cwd"), "{error}");
        }
        for cwd in ["", ".", "sub", "sub/dir", "sub\\dir"] {
            let mut manifest = parsed(HELLO);
            manifest.cwd = Some(cwd.to_owned());
            manifest
                .check()
                .unwrap_or_else(|error| panic!("{cwd:?}: {error}"));
        }
    }
    #[test]
    fn a_transport_other_than_stdio_is_refused() {
        let mut manifest = parsed(HELLO);
        manifest.transport = Some("sse".to_owned());
        let error = manifest.check().expect_err("v1 speaks stdio");
        assert!(
            matches!(error, ManifestError::Transport { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("transport"), "{error}");

        let mut manifest = parsed(HELLO);
        manifest.transport = Some("stdio".to_owned());
        manifest.check().expect("stdio is the transport v1 has");
    }
    #[test]
    fn an_env_key_that_is_not_an_identifier_is_refused() {
        for key in ["", "1HELLO", "HELLO-GREETING", "HELLO GREETING", "héllo"] {
            let mut manifest = parsed(HELLO);
            manifest.env.insert(key.to_owned(), "x".to_owned());
            let error = manifest.check().expect_err(key);
            assert!(matches!(error, ManifestError::EnvKey { .. }), "{key:?}");
            assert!(error.to_string().contains("env"), "{error}");
        }
        for key in ["HELLO", "_HELLO", "HELLO_1"] {
            let mut manifest = parsed(HELLO);
            manifest.env.insert(key.to_owned(), "x".to_owned());
            manifest
                .check()
                .unwrap_or_else(|error| panic!("{key:?}: {error}"));
        }
    }
    #[test]
    fn a_tool_name_outside_the_charset_or_length_is_refused() {
        for tool in [
            "",
            "has space",
            "semi;colon",
            "slash/name",
            "héllo",
            &"t".repeat(65),
        ] {
            let error = tool_name("hello", tool).expect_err(tool);
            assert!(matches!(error, ManifestError::ToolName { .. }), "{tool:?}");
            assert!(error.to_string().contains("tool"), "{error}");
        }
        for tool in ["greet", "greet_2", "greet-2", "greet.read", &"t".repeat(64)] {
            assert_eq!(
                tool_name("hello", tool).expect(tool),
                format!("hello.{tool}")
            );
        }
    }
    #[test]
    fn the_field_and_the_reason_compose_the_sentence() {
        let mut manifest = parsed(HELLO);
        manifest.namespace = "Hello".to_owned();
        let error = manifest.check().expect_err("the namespace is invalid");
        assert_eq!(error.field(), "namespace");
        assert_eq!(
            error.to_string(),
            format!("{}: {}", error.field(), error.reason()),
            "a caller can show the field and the reason without matching on the variant"
        );
        assert!(error.reason().contains("must match"), "{error}");

        for (text, field) in [
            (HELLO.replace("\"hello\"", "\"Hello\""), "namespace"),
            (HELLO.replace("\"0.1.0\"", "\"0.1\""), "version"),
            (HELLO.replace("\"id\"", "\"id2\""), "plugin.json"),
        ] {
            let error = PluginManifest::parse(&text)
                .and_then(|manifest| manifest.check())
                .expect_err("the manifest is invalid");
            assert_eq!(error.field(), field, "{text}: {error}");
        }
    }
    #[test]
    fn a_tool_name_is_namespaced_by_its_plugin() {
        assert_eq!(tool_name("hello", "greet").unwrap(), "hello.greet");
        // A namespace that is not a namespace is the namespace rule's refusal, not the tool's.
        let error = tool_name("Hello", "greet").expect_err("the namespace is checked too");
        assert!(
            matches!(error, ManifestError::Namespace { .. }),
            "{error:?}"
        );
    }
}
