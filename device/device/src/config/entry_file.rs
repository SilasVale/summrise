//! The persisted entry door file: `<data>/entry.json`.
//!
//! Read after the command line and environment have spoken, for every entry door fact those
//! direct instructions did not name. A file that exists must be private to its owner (0600 on
//! Unix, a protected DACL on Windows) because it names the certificate and key of a public
//! listener.

use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use super::{Config, ConfigError, ENTRY_FILE};

impl Config {
    /// Read `<data>/entry.json` for every entry door fact the `--entry-*` flags did not name.
    ///
    /// Absent is the normal case and a no-op: the door stays off. A file that exists must be
    /// private (0600 on Unix, a protected DACL on Windows) because it names the certificate and
    /// key of a public listener. Flags win over the file fact by fact, so a development override
    /// does not have to restate the whole door.
    pub fn resolve_entry_file(&mut self) -> Result<(), ConfigError> {
        let path = self.data.join(ENTRY_FILE);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: error.to_string(),
                })
            }
        };
        if !metadata.is_file() {
            return Err(ConfigError::EntryFile {
                path,
                detail: "not a regular file".to_owned(),
            });
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = metadata.permissions().mode() & 0o777;
            if mode & 0o077 != 0 {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: format!(
                        "mode {mode:04o}; it names the entry door's certificate and key and must \
                         be 0600"
                    ),
                });
            }
        }
        #[cfg(windows)]
        {
            summrise_winsec::verify(&path).map_err(|detail| ConfigError::EntryFile {
                path: path.clone(),
                detail,
            })?;
        }
        let text = fs::read_to_string(&path).map_err(|error| ConfigError::EntryFile {
            path: path.clone(),
            detail: error.to_string(),
        })?;
        let file: EntryDoorFile =
            serde_json::from_str(&text).map_err(|error| ConfigError::EntryFile {
                path: path.clone(),
                detail: error.to_string(),
            })?;
        if self.entry.public_bind.is_none() {
            if let Some(bind) = &file.public_bind {
                self.entry.public_bind =
                    Some(bind.parse().map_err(|_| ConfigError::EntryFile {
                        path: path.clone(),
                        detail: format!("public_bind '{bind}' is not an address:port"),
                    })?);
            }
        }
        if self.entry.tls_cert_file.is_none() {
            self.entry.tls_cert_file = file.tls_cert_file;
        }
        if self.entry.tls_key_file.is_none() {
            self.entry.tls_key_file = file.tls_key_file;
        }
        if self.entry.allowed_hosts.is_empty() {
            self.entry.allowed_hosts = file.allowed_hosts;
        }
        if self.entry.trusted_proxy.is_none() {
            if let Some(proxy) = &file.trusted_proxy {
                self.entry.trusted_proxy =
                    Some(proxy.parse().map_err(|_| ConfigError::EntryFile {
                        path: path.clone(),
                        detail: format!("trusted_proxy '{proxy}' is not an IP address"),
                    })?);
            }
        }
        if self.entry.control_plane.is_none() {
            self.entry.control_plane = file.control_plane;
        }
        for host in &self.entry.allowed_hosts {
            if host.trim().is_empty() {
                return Err(ConfigError::EntryFile {
                    path,
                    detail: "allowed_hosts names an empty host".to_owned(),
                });
            }
        }
        self.entry.allowed_hosts = self
            .entry
            .allowed_hosts
            .iter()
            .map(|host| host.trim().to_ascii_lowercase())
            .collect();
        Ok(())
    }
}

/// The shape an operator writes at `<data>/entry.json`.
///
/// `deny_unknown_fields`: a field this build does not understand is a door configuration written
/// by a newer build, and ignoring it would start a public listener with a fact the operator did
/// choose silently dropped.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryDoorFile {
    #[serde(default)]
    public_bind: Option<String>,
    #[serde(default)]
    tls_cert_file: Option<PathBuf>,
    #[serde(default)]
    tls_key_file: Option<PathBuf>,
    #[serde(default)]
    allowed_hosts: Vec<String>,
    #[serde(default)]
    trusted_proxy: Option<String>,
    /// The control-plane peer the entry asks for its two bootstrap calls (C3-3).
    #[serde(default)]
    control_plane: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::super::{ENTRY_BIND_FLAG, ENTRY_HOST_FLAG};
    use super::*;

    #[cfg(unix)]
    fn entry_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-entry-config-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    /// **A PUBLIC DOOR'S CONFIGURATION FILE IS A PRIVATE FACT.** It names the certificate and key,
    /// so a mode any other user can read is refused by name, exactly like the console link.
    #[cfg(unix)]
    #[test]
    fn the_entry_config_file_must_be_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("private");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(
            &path,
            r#"{"public_bind":"127.0.0.1:7738","tls_cert_file":"leaf.pem","tls_key_file":"leaf-key.pem","allowed_hosts":["9vh.summrise.internal"]}"#,
        )
        .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("a world-readable file");

        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
            ],
            &[],
        )
        .expect("the command line is valid");
        let error = config
            .resolve_entry_file()
            .expect_err("a world-readable entry file is refused");
        assert!(matches!(error, ConfigError::EntryFile { .. }), "{error:?}");
        assert!(error.to_string().contains("0600"), "{error}");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        config.resolve_entry_file().expect("0600 is private");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:7738".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["9vh.summrise.internal".to_owned()]
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Flags win over the file fact by fact: a development override does not restate the door.
    #[cfg(unix)]
    #[test]
    fn the_entry_flags_win_over_the_file_fact_by_fact() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("flags");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(
            &path,
            r#"{"public_bind":"0.0.0.0:7738","tls_cert_file":"file-leaf.pem","tls_key_file":"file-key.pem","allowed_hosts":["File.Host"],"trusted_proxy":"100.85.163.159"}"#,
        )
        .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
                ENTRY_BIND_FLAG,
                "127.0.0.1:9000",
                ENTRY_HOST_FLAG,
                "Flag.Host",
            ],
            &[],
        )
        .expect("the command line is valid");
        config.resolve_entry_file().expect("the file is read");
        assert_eq!(
            config.entry.public_bind,
            Some("127.0.0.1:9000".parse().expect("an address"))
        );
        assert_eq!(
            config.entry.allowed_hosts,
            vec!["flag.host".to_owned()],
            "the flag's list wins and is normalized"
        );
        // Facts the flags did not name still come from the file.
        assert_eq!(
            config.entry.tls_cert_file,
            Some(PathBuf::from("file-leaf.pem"))
        );
        assert_eq!(
            config.entry.tls_key_file,
            Some(PathBuf::from("file-key.pem"))
        );
        assert_eq!(
            config.entry.trusted_proxy,
            Some("100.85.163.159".parse().expect("an address"))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A file with no `public_bind` is a door that stays off; its other facts are read but unused.
    #[cfg(unix)]
    #[test]
    fn an_entry_file_without_public_bind_leaves_the_door_off() {
        use std::os::unix::fs::PermissionsExt;

        let dir = entry_dir("off");
        let path = dir.join(ENTRY_FILE);
        std::fs::write(&path, r#"{"allowed_hosts":["9vh.summrise.internal"]}"#)
            .expect("the entry file");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("a private file");
        let mut config = parse(
            &[
                "--install",
                "/opt/summrise",
                "--data",
                dir.to_str().expect("UTF-8"),
            ],
            &[],
        )
        .expect("the command line is valid");
        config.resolve_entry_file().expect("the file is read");
        assert_eq!(config.entry.public_bind, None, "no bind, no door");
        std::fs::remove_dir_all(&dir).ok();
    }
}
