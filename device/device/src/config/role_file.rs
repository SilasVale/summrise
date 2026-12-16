//! The persisted role file: `<data>/role.json`, the hub role and its deployment facts.
//!
//! A device is a **node** unless an operator deliberately wrote `<data>/role.json` naming the
//! `hub` role. There is no auto-detection and no `SUMMRISE_ROLE` environment variable: a public
//! listener and the control home must be deliberate operator instructions. The file is private
//! (0600 on Unix, a protected DACL on Windows) because it names the hub entry and the custody
//! paths; a half, unknown or misplaced configuration is a startup refusal, never a silent node
//! fallback.
//!
//! The `--role`, `--entry-bind`, `--entry-host`, `--entry-trusted-proxy` and subkey flags are
//! dev/test overrides that win fact-by-fact over the file. The persisted shape is:
//!
//! ```json
//! {
//!   "role": "hub",
//!   "entry": {
//!     "bind": "127.0.0.1:7738",
//!     "allowed_hosts": ["console.saisi.online"],
//!     "trusted_proxy": "127.0.0.1"
//!   },
//!   "control": {
//!     "store_dir": "control",
//!     "subkey_key_file": "control/subkey.seed",
//!     "subkey_certificate_file": "control/subkey.cert.json",
//!     "root_public_key_file": "secrets/root.pub",
//!     "operator_token_file": "secrets/operator.token",
//!     "min_epoch": 0
//!   }
//! }
//! ```
//!
//! `entry.bind` is loopback-only (loopback HTTP behind the deployment's TLS reverse proxy; TLS is
//! the proxy's, never the entry's). `entry.allowed_hosts` is the public origin's host allowlist
//! (the Host gate and the origin policy). `control.store_dir` is relative to `<data>` with no
//! `..`; the custody paths are relative to `<data>` or absolute. `control.root_public_key_file`
//! is optional: the configured root anchor is cross-checked against a real build pin (they must
//! agree) and wins over the build pin when the build carries only the placeholder. On a hub both
//! `entry` and `control` are required; on a node both are absent. `control.operator_token_file`
//! is optional and relative to `<data>` (no `..`, outside `control.store_dir`); when absent it
//! resolves to `<data>/secrets/operator.token`, the deployment's canonical custody path.

use std::net::{IpAddr, SocketAddr};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::consts::{
    ENTRY_BIND_FLAG, ENTRY_HOST_FLAG, ENTRY_TRUSTED_PROXY_FLAG, ROLE_FILE, ROLE_FLAG,
    ROOT_PUBLIC_KEY_FILE_FLAG, SUBKEY_CERTIFICATE_FILE_FLAG, SUBKEY_KEY_FILE_FLAG,
    SUBKEY_MIN_EPOCH_FLAG,
};
use super::ConfigError;

/// The role this process plays, resolved from `<data>/role.json` and the `--role` override.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// A node: local runtime + local entry only; never opens the control role, never binds the
    /// hub entry, never enrolls or mints.
    #[default]
    Node,
    /// The workspace hub: local runtime + hub entry + in-process control role.
    Hub,
}

impl Role {
    /// The role's wire/file spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Node => "node",
            Role::Hub => "hub",
        }
    }

    /// Parse the two accepted spellings; anything else is `None` (the caller refuses by name).
    pub fn parse(text: &str) -> Option<Role> {
        match text {
            "node" => Some(Role::Node),
            "hub" => Some(Role::Hub),
            _ => None,
        }
    }
}

/// The hub entry's deployment facts: a loopback HTTP listener behind the deployment's TLS reverse
/// proxy, the public origin's host allowlist, and the one proxy address whose forwarded headers
/// are believed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubEntryConfig {
    /// The loopback address the hub entry binds (`127.0.0.1:<port>`; default `127.0.0.1:7738`).
    /// The deployment's reverse proxy owns TLS and the public port; the entry never binds a
    /// non-loopback address.
    pub bind: SocketAddr,
    /// The public origin's host names (no port, lowercase). They drive the Host gate and the
    /// browser origin policy; empty is refused for a hub.
    pub allowed_hosts: Vec<String>,
    /// The one proxy peer address whose `X-Forwarded-*` headers are believed; `None` believes none.
    pub trusted_proxy: Option<IpAddr>,
}

impl Default for HubEntryConfig {
    fn default() -> Self {
        HubEntryConfig {
            bind: default_hub_entry_bind(),
            allowed_hosts: Vec::new(),
            trusted_proxy: None,
        }
    }
}

/// The default loopback hub-entry bind: port 7738 (the design default). A deployment may choose
/// another loopback port in `role.json` (the final deployment uses `127.0.0.1:7736` so its reverse
/// proxy changes only the upstream address).
pub fn default_hub_entry_bind() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 7_738))
}

/// The control role's deployment facts: where the control store lives under `<data>`, where the
/// epoch custody files live, and the accepted revocation floor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlDeployment {
    /// The control store directory, relative to `<data>` (default `control`). One hub move unit.
    pub store_dir: PathBuf,
    /// The epoch subkey seed, relative to `<data>` or absolute (default `control/subkey.seed`).
    pub subkey_key_file: PathBuf,
    /// The root-signed epoch subkey certificate, relative to `<data>` or absolute.
    pub subkey_certificate_file: PathBuf,
    /// The configured workspace root anchor public key file (64 lowercase hex), relative to
    /// `<data>` or absolute. `None` means the build pin is the only anchor.
    pub root_public_key_file: Option<PathBuf>,
    /// The configured operator token file, relative to `<data>` with no `..` and outside
    /// `control.store_dir`. `None` resolves to the canonical `<data>/secrets/operator.token`.
    pub operator_token_file: Option<PathBuf>,
    /// The lowest epoch subkey this hub still accepts (revocation floor).
    pub min_epoch: u64,
}

impl Default for ControlDeployment {
    fn default() -> Self {
        ControlDeployment {
            store_dir: PathBuf::from("control"),
            subkey_key_file: PathBuf::from("control/subkey.seed"),
            subkey_certificate_file: PathBuf::from("control/subkey.cert.json"),
            root_public_key_file: None,
            operator_token_file: None,
            min_epoch: 0,
        }
    }
}

impl ControlDeployment {
    /// The control store directory under `data`.
    pub fn store_path(&self, data: &Path) -> PathBuf {
        data.join(&self.store_dir)
    }

    /// The epoch subkey seed path: relative to `data` unless it is already absolute.
    pub fn subkey_key_path(&self, data: &Path) -> PathBuf {
        resolve_under(data, &self.subkey_key_file)
    }

    /// The epoch subkey certificate path: relative to `data` unless it is already absolute.
    pub fn subkey_certificate_path(&self, data: &Path) -> PathBuf {
        resolve_under(data, &self.subkey_certificate_file)
    }

    /// The configured root anchor path, resolved relative to `data` unless absolute. `None`
    /// when the file did not name one: the build pin is then the only anchor.
    pub fn root_anchor_path(&self, data: &Path) -> Option<PathBuf> {
        self.root_public_key_file
            .as_ref()
            .map(|path| resolve_under(data, path))
    }

    /// The operator token path, resolved relative to `data`: the configured
    /// `control.operator_token_file`, else the canonical `<data>/secrets/operator.token`.
    pub fn operator_token_path(&self, data: &Path) -> PathBuf {
        match &self.operator_token_file {
            Some(path) => resolve_under(data, path),
            None => data.join("secrets").join("operator.token"),
        }
    }
}

fn resolve_under(data: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        data.join(path)
    }
}

/// The resolved role facts a [`Config`](super::Config) carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleConfig {
    /// The resolved role (`node` unless the file or `--role` names `hub`).
    pub role: Role,
    /// The hub entry facts; meaningful only when `role == Role::Hub`.
    pub hub_entry: HubEntryConfig,
    /// The control role deployment facts; meaningful only when `role == Role::Hub`.
    pub control: ControlDeployment,
}

/// Flag-supplied facts before `<data>/role.json` is consulted. `None` (or an empty host list)
/// means the flag did not name that fact, so the file (or the default) supplies it.
#[derive(Clone, Debug, Default)]
pub(crate) struct RoleOverrides {
    pub(crate) role: Option<Role>,
    pub(crate) entry_bind: Option<SocketAddr>,
    pub(crate) entry_hosts: Vec<String>,
    pub(crate) entry_trusted_proxy: Option<IpAddr>,
    pub(crate) subkey_key_file: Option<PathBuf>,
    pub(crate) subkey_certificate_file: Option<PathBuf>,
    pub(crate) root_public_key_file: Option<PathBuf>,
    pub(crate) subkey_min_epoch: Option<u64>,
}

impl RoleConfig {
    /// Resolve the role from `<data>/role.json` and the flag overrides.
    ///
    /// Absent is the normal case: a node with no file and no hub flags. A file that exists must be
    /// private and well-formed; a half hub, an unknown role or a node carrying entry/control facts
    /// is refused by name. Flags win fact-by-fact over the file; hub flags on a resolved node are a
    /// misconfiguration, not silently ignored.
    pub(crate) fn resolve(
        data: &Path,
        overrides: RoleOverrides,
    ) -> Result<RoleConfig, ConfigError> {
        let path = data.join(ROLE_FILE);
        let file = read_role_file(&path)?;
        let file_role = match &file {
            Some(RoleFile::Node) => Some(Role::Node),
            Some(RoleFile::Hub(_)) => Some(Role::Hub),
            None => None,
        };
        let file_hub_entry = match &file {
            Some(RoleFile::Hub(file)) => Some(&file.entry),
            _ => None,
        };
        let file_control = match &file {
            Some(RoleFile::Hub(file)) => Some(&file.control),
            _ => None,
        };
        let role = overrides.role.or(file_role).unwrap_or(Role::Node);
        match role {
            Role::Hub => resolve_hub(&path, overrides, file_hub_entry, file_control, file_role),
            Role::Node => resolve_node(&path, overrides, file_role),
        }
    }
}

/// A parsed role file: either a node (no other facts) or a complete hub.
#[derive(Debug)]
enum RoleFile {
    Node,
    Hub(Box<HubRoleFile>),
}

#[derive(Debug)]
struct HubRoleFile {
    entry: HubEntryFile,
    control: ControlFile,
}

#[derive(Debug, Default)]
struct HubEntryFile {
    bind: Option<SocketAddr>,
    allowed_hosts: Vec<String>,
    trusted_proxy: Option<IpAddr>,
}

#[derive(Debug)]
struct ControlFile {
    store_dir: PathBuf,
    subkey_key_file: PathBuf,
    subkey_certificate_file: PathBuf,
    root_public_key_file: Option<PathBuf>,
    operator_token_file: Option<PathBuf>,
    min_epoch: u64,
}

/// The raw JSON shape; unknown fields are refused, so a typo cannot be silently dropped.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoleFile {
    role: String,
    #[serde(default)]
    entry: Option<RawEntry>,
    #[serde(default)]
    control: Option<RawControl>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    #[serde(default)]
    bind: Option<String>,
    #[serde(default)]
    allowed_hosts: Vec<String>,
    #[serde(default)]
    trusted_proxy: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawControl {
    #[serde(default)]
    store_dir: Option<String>,
    #[serde(default)]
    subkey_key_file: Option<String>,
    #[serde(default)]
    subkey_certificate_file: Option<String>,
    #[serde(default)]
    root_public_key_file: Option<String>,
    #[serde(default)]
    operator_token_file: Option<String>,
    #[serde(default)]
    min_epoch: Option<u64>,
}

fn role_error(path: &Path, detail: impl Into<String>) -> ConfigError {
    ConfigError::RoleFile {
        path: path.to_path_buf(),
        detail: detail.into(),
    }
}

/// Read and validate `<data>/role.json`; absent is `Ok(None)`.
fn read_role_file(path: &Path) -> Result<Option<RoleFile>, ConfigError> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(role_error(path, error.to_string())),
    };
    if !metadata.is_file() {
        return Err(role_error(path, "not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(role_error(
                path,
                format!(
                    "mode {mode:04o}; it names the hub role and control deployment facts and \
                     must be 0600"
                ),
            ));
        }
    }
    #[cfg(windows)]
    {
        summrise_winsec::verify(path).map_err(|detail| role_error(path, detail))?;
    }
    let text =
        std::fs::read_to_string(path).map_err(|error| role_error(path, error.to_string()))?;
    let raw: RawRoleFile = serde_json::from_str(&text)
        .map_err(|error| role_error(path, format!("not a valid role document: {error}")))?;
    let role = Role::parse(&raw.role)
        .ok_or_else(|| role_error(path, format!("unknown role '{}'", raw.role)))?;
    match role {
        Role::Node => {
            if raw.entry.is_some() || raw.control.is_some() {
                return Err(role_error(
                    path,
                    "a node names no entry or control facts; remove them or change the role to \"hub\"",
                ));
            }
            Ok(Some(RoleFile::Node))
        }
        Role::Hub => {
            let raw_entry = raw.entry.ok_or_else(|| {
                role_error(
                    path,
                    "no `entry` object: a hub requires entry (bind, allowed_hosts, trusted_proxy)",
                )
            })?;
            let raw_control = raw.control.ok_or_else(|| {
                role_error(
                    path,
                    "no `control` object: a hub requires control (store_dir, subkey paths, min_epoch)",
                )
            })?;
            let entry = parse_entry(path, raw_entry)?;
            let control = parse_control(path, raw_control)?;
            Ok(Some(RoleFile::Hub(Box::new(HubRoleFile {
                entry,
                control,
            }))))
        }
    }
}

fn parse_entry(path: &Path, raw: RawEntry) -> Result<HubEntryFile, ConfigError> {
    let bind = match raw.bind.as_deref() {
        None => None,
        Some(text) => {
            let bind: SocketAddr = text.parse().map_err(|_| {
                role_error(path, format!("entry.bind '{text}' is not an address:port"))
            })?;
            if !bind.ip().is_loopback() {
                return Err(role_error(
                    path,
                    format!(
                        "entry.bind '{bind}' is not a loopback address; entries bind loopback \
                         only (TLS is the reverse proxy's)"
                    ),
                ));
            }
            Some(bind)
        }
    };
    let trusted_proxy = match raw.trusted_proxy.as_deref() {
        None => None,
        Some(text) => Some(text.parse::<IpAddr>().map_err(|_| {
            role_error(
                path,
                format!("entry.trusted_proxy '{text}' is not an IP address"),
            )
        })?),
    };
    let mut allowed_hosts = Vec::with_capacity(raw.allowed_hosts.len());
    for host in raw.allowed_hosts {
        let host = host.trim().to_ascii_lowercase();
        if !crate::entry::headers::valid_allowed_host(&host) {
            return Err(role_error(
                path,
                format!("entry.allowed_hosts names '{host}', which is not a host name"),
            ));
        }
        allowed_hosts.push(host);
    }
    Ok(HubEntryFile {
        bind,
        allowed_hosts,
        trusted_proxy,
    })
}

fn parse_control(path: &Path, raw: RawControl) -> Result<ControlFile, ConfigError> {
    let store_dir = match raw.store_dir.as_deref() {
        None => PathBuf::from("control"),
        Some(text) => {
            let dir = PathBuf::from(text);
            if !valid_store_dir(&dir) {
                return Err(role_error(
                    path,
                    format!(
                        "control.store_dir '{text}' must be a relative directory under <data> \
                         with no '..' component"
                    ),
                ));
            }
            dir
        }
    };
    let subkey_key_file = custody_field(path, raw.subkey_key_file, "control.subkey_key_file")?;
    let subkey_certificate_file = custody_field(
        path,
        raw.subkey_certificate_file,
        "control.subkey_certificate_file",
    )?;
    let root_public_key_file = match raw.root_public_key_file {
        None => None,
        Some(text) => {
            let value = PathBuf::from(text.trim());
            if value.as_os_str().is_empty() {
                return Err(role_error(
                    path,
                    "control.root_public_key_file names no file",
                ));
            }
            Some(value)
        }
    };
    let operator_token_file = match raw.operator_token_file {
        None => None,
        Some(text) => {
            let value = PathBuf::from(text.trim());
            if value.as_os_str().is_empty() {
                return Err(role_error(
                    path,
                    "control.operator_token_file names no file",
                ));
            }
            if !valid_relative_under_data(&value) {
                return Err(role_error(
                    path,
                    format!(
                        "control.operator_token_file '{text}' must be a relative path under \
                         <data> with no '..' component"
                    ),
                ));
            }
            if path_within_store(&value, &store_dir) {
                return Err(role_error(
                    path,
                    format!(
                        "control.operator_token_file '{text}' must stay outside \
                         control.store_dir"
                    ),
                ));
            }
            Some(value)
        }
    };
    let min_epoch = raw.min_epoch.unwrap_or(0);
    Ok(ControlFile {
        store_dir,
        subkey_key_file,
        subkey_certificate_file,
        root_public_key_file,
        operator_token_file,
        min_epoch,
    })
}

fn custody_field(path: &Path, value: Option<String>, field: &str) -> Result<PathBuf, ConfigError> {
    match value {
        None => Ok(PathBuf::from(match field {
            "control.subkey_key_file" => "control/subkey.seed",
            _ => "control/subkey.cert.json",
        })),
        Some(text) => {
            let value = PathBuf::from(text.trim());
            if value.as_os_str().is_empty() {
                return Err(role_error(path, format!("{field} names no file")));
            }
            Ok(value)
        }
    }
}

/// A store directory relative to `<data>`: not absolute, no `..`, at least one normal component.
fn valid_store_dir(dir: &Path) -> bool {
    valid_relative_under_data(dir)
}

/// A path relative to `<data>`: not absolute and no `..`, at least one normal component.
fn valid_relative_under_data(path: &Path) -> bool {
    let mut normal = 0usize;
    for component in path.components() {
        match component {
            Component::Normal(_) => normal += 1,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    normal > 0
}

/// Whether `path`, already relative and free of `..`, lies inside `store_dir`.
fn path_within_store(path: &Path, store_dir: &Path) -> bool {
    let path_components: Vec<_> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    let store_components: Vec<_> = store_dir
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    !store_components.is_empty()
        && path_components.len() >= store_components.len()
        && path_components[..store_components.len()] == store_components[..]
}

fn resolve_hub(
    path: &Path,
    overrides: RoleOverrides,
    file_entry: Option<&HubEntryFile>,
    file_control: Option<&ControlFile>,
    file_role: Option<Role>,
) -> Result<RoleConfig, ConfigError> {
    let mut entry = HubEntryConfig::default();
    if let Some(file_entry) = file_entry {
        if let Some(bind) = file_entry.bind {
            entry.bind = bind;
        }
        entry.allowed_hosts = file_entry.allowed_hosts.clone();
        entry.trusted_proxy = file_entry.trusted_proxy;
    }
    if let Some(bind) = overrides.entry_bind {
        if !bind.ip().is_loopback() {
            return Err(ConfigError::Invalid {
                option: ENTRY_BIND_FLAG,
                value: bind.to_string(),
                expected: "a loopback address:port (entries bind loopback only)",
            });
        }
        entry.bind = bind;
    }
    if !overrides.entry_hosts.is_empty() {
        let mut hosts = Vec::with_capacity(overrides.entry_hosts.len());
        for host in overrides.entry_hosts {
            let host = host.trim().to_ascii_lowercase();
            if !crate::entry::headers::valid_allowed_host(&host) {
                return Err(ConfigError::Invalid {
                    option: ENTRY_HOST_FLAG,
                    value: host,
                    expected: "a bare host name (no scheme, port or path)",
                });
            }
            hosts.push(host);
        }
        entry.allowed_hosts = hosts;
    }
    if let Some(proxy) = overrides.entry_trusted_proxy {
        entry.trusted_proxy = Some(proxy);
    }
    if entry.allowed_hosts.is_empty() {
        return Err(role_error(
            path,
            format!(
                "a hub names no entry.allowed_hosts (pass --entry-host or write them in {})",
                path.display()
            ),
        ));
    }
    if !entry.bind.ip().is_loopback() {
        return Err(role_error(
            path,
            format!("entry.bind '{}' is not a loopback address", entry.bind),
        ));
    }

    let mut control = ControlDeployment::default();
    if let Some(file_control) = file_control {
        control.store_dir = file_control.store_dir.clone();
        control.subkey_key_file = file_control.subkey_key_file.clone();
        control.subkey_certificate_file = file_control.subkey_certificate_file.clone();
        control.root_public_key_file = file_control.root_public_key_file.clone();
        control.operator_token_file = file_control.operator_token_file.clone();
        control.min_epoch = file_control.min_epoch;
    }
    if let Some(path_buf) = overrides.subkey_key_file {
        if path_buf.as_os_str().is_empty() {
            return Err(ConfigError::Invalid {
                option: SUBKEY_KEY_FILE_FLAG,
                value: String::new(),
                expected: "the epoch subkey seed file path",
            });
        }
        control.subkey_key_file = path_buf;
    }
    if let Some(path_buf) = overrides.subkey_certificate_file {
        if path_buf.as_os_str().is_empty() {
            return Err(ConfigError::Invalid {
                option: SUBKEY_CERTIFICATE_FILE_FLAG,
                value: String::new(),
                expected: "the epoch subkey certificate file path",
            });
        }
        control.subkey_certificate_file = path_buf;
    }
    if let Some(path_buf) = overrides.root_public_key_file {
        if path_buf.as_os_str().is_empty() {
            return Err(ConfigError::Invalid {
                option: ROOT_PUBLIC_KEY_FILE_FLAG,
                value: String::new(),
                expected: "the workspace root anchor public key file path",
            });
        }
        control.root_public_key_file = Some(path_buf);
    }
    if let Some(min_epoch) = overrides.subkey_min_epoch {
        control.min_epoch = min_epoch;
    }
    let _ = file_role;
    Ok(RoleConfig {
        role: Role::Hub,
        hub_entry: entry,
        control,
    })
}

fn resolve_node(
    _path: &Path,
    overrides: RoleOverrides,
    file_role: Option<Role>,
) -> Result<RoleConfig, ConfigError> {
    // A node with hub flags is a misconfiguration: the entry, custody and control facts belong
    // to the hub role only. An explicit `--role node` over a hub file is allowed (the override
    // wins fact-by-fact); the file's own hub facts are ignored, not a second listener.
    let _ = file_role;
    if let Some(role) = overrides.role {
        if role != Role::Node {
            unreachable!("resolve_node is only reached for the node role");
        }
    }
    let misplaced = [
        overrides.entry_bind.is_some().then_some(ENTRY_BIND_FLAG),
        (!overrides.entry_hosts.is_empty()).then_some(ENTRY_HOST_FLAG),
        overrides
            .entry_trusted_proxy
            .is_some()
            .then_some(ENTRY_TRUSTED_PROXY_FLAG),
        overrides
            .subkey_key_file
            .is_some()
            .then_some(SUBKEY_KEY_FILE_FLAG),
        overrides
            .subkey_certificate_file
            .is_some()
            .then_some(SUBKEY_CERTIFICATE_FILE_FLAG),
        overrides
            .root_public_key_file
            .is_some()
            .then_some(ROOT_PUBLIC_KEY_FILE_FLAG),
        overrides
            .subkey_min_epoch
            .is_some()
            .then_some(SUBKEY_MIN_EPOCH_FLAG),
    ]
    .into_iter()
    .flatten()
    .next();
    if let Some(flag) = misplaced {
        return Err(ConfigError::Invalid {
            option: flag,
            value: "(given)".to_owned(),
            expected: "only with the hub role (--role hub, or role.json naming \"hub\")",
        });
    }
    let _ = ROLE_FLAG;
    Ok(RoleConfig::default())
}

#[cfg(test)]
mod tests {
    use super::super::tests::parse;
    use super::*;

    #[cfg(unix)]
    fn role_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "summrise-role-config-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        dir
    }

    #[cfg(unix)]
    fn write_role(dir: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(ROLE_FILE);
        std::fs::write(&path, text).expect("write role.json");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("private mode");
    }

    #[cfg(unix)]
    fn hub_json() -> &'static str {
        r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["Console.Saisi.Online"],"trusted_proxy":"127.0.0.1"},"control":{"store_dir":"control","subkey_key_file":"control/subkey.seed","subkey_certificate_file":"control/subkey.cert.json","min_epoch":2}}"#
    }

    #[cfg(unix)]
    #[test]
    fn role_json_absent_is_node_and_explicit_hub_is_hub() {
        let dir = role_dir("absent");
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("node config");
        assert_eq!(config.role.role, Role::Node);
        assert!(config.role.hub_entry.allowed_hosts.is_empty());

        write_role(&dir, hub_json());
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("hub config");
        assert_eq!(config.role.role, Role::Hub);
        assert_eq!(
            config.role.hub_entry.bind,
            "127.0.0.1:7736".parse().unwrap()
        );
        assert_eq!(
            config.role.hub_entry.allowed_hosts,
            vec!["console.saisi.online"]
        );
        assert_eq!(
            config.role.hub_entry.trusted_proxy,
            Some("127.0.0.1".parse().unwrap())
        );
        assert_eq!(config.role.control.store_dir, PathBuf::from("control"));
        assert_eq!(config.role.control.min_epoch, 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_node_role_file_names_no_entry_or_control() {
        let dir = role_dir("node");
        write_role(&dir, r#"{"role":"node"}"#);
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("explicit node is a node");
        assert_eq!(config.role.role, Role::Node);

        write_role(
            &dir,
            r#"{"role":"node","entry":{"allowed_hosts":["console.example"]}}"#,
        );
        let error = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect_err("misplaced entry facts on a node refuse");
        assert!(matches!(error, ConfigError::RoleFile { .. }), "{error}");
        assert!(error.to_string().contains("entry or control"));
    }

    #[cfg(unix)]
    #[test]
    fn a_malformed_or_half_hub_role_file_refuses_startup() {
        let dir = role_dir("half");
        for (name, text) in [
            ("bad json", "{"),
            ("unknown role", r#"{"role":"leader"}"#),
            ("no entry", r#"{"role":"hub","control":{}}"#),
            (
                "no control",
                r#"{"role":"hub","entry":{"allowed_hosts":["h"]}}"#,
            ),
            ("half entry", r#"{"role":"hub","entry":{},"control":{}}"#),
            (
                "unknown field",
                r#"{"role":"hub","entry":{"allowed_hosts":["h"]},"control":{},"extra":1}"#,
            ),
        ] {
            write_role(&dir, text);
            let error = parse(
                &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
                &[],
            )
            .expect_err(name);
            assert!(
                matches!(error, ConfigError::RoleFile { .. }),
                "{name}: {error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_entry_bind_outside_loopback_is_refused() {
        let dir = role_dir("loopback");
        for bind in ["0.0.0.0:7736", "192.168.1.4:7736", "[::]:7736"] {
            write_role(
                &dir,
                &format!(
                    r#"{{"role":"hub","entry":{{"bind":"{bind}","allowed_hosts":["h"]}},"control":{{}}}}"#
                ),
            );
            let error = parse(
                &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
                &[],
            )
            .expect_err("non-loopback bind");
            assert!(
                matches!(error, ConfigError::RoleFile { .. }),
                "{bind}: {error}"
            );
            assert!(error.to_string().contains("loopback"), "{bind}: {error}");
        }
        // The dev override refuses a non-loopback value the same way.
        let dir = role_dir("loopback-flag");
        let error = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--role",
                "hub",
                "--entry-bind",
                "0.0.0.0:7738",
                "--entry-host",
                "console.example",
            ],
            &[],
        )
        .expect_err("non-loopback flag");
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn the_role_flags_win_over_the_file_fact_by_fact() {
        let dir = role_dir("flags");
        write_role(&dir, hub_json());
        let config = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--entry-bind",
                "127.0.0.1:7777",
                "--entry-host",
                "override.example",
                "--entry-trusted-proxy",
                "127.0.0.2",
                "--subkey-min-epoch",
                "5",
                "--root-public-key-file",
                "/etc/summrise/root.pub",
            ],
            &[],
        )
        .expect("flags win");
        assert_eq!(
            config.role.hub_entry.bind,
            "127.0.0.1:7777".parse().unwrap()
        );
        assert_eq!(
            config.role.hub_entry.allowed_hosts,
            vec!["override.example"]
        );
        assert_eq!(
            config.role.hub_entry.trusted_proxy,
            Some("127.0.0.2".parse().unwrap())
        );
        assert_eq!(config.role.control.min_epoch, 5);
        assert_eq!(
            config.role.control.root_public_key_file,
            Some(PathBuf::from("/etc/summrise/root.pub")),
            "the root anchor flag overrides the file"
        );
        // The facts not overridden still come from the file.
        assert_eq!(
            config.role.control.subkey_key_file,
            PathBuf::from("control/subkey.seed")
        );

        // `--role node` over a hub file is a dev override, not a second listener.
        let config = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--role",
                "node",
            ],
            &[],
        )
        .expect("role override");
        assert_eq!(config.role.role, Role::Node);
    }

    #[cfg(unix)]
    #[test]
    fn hub_flags_without_the_hub_role_are_misplaced() {
        let dir = role_dir("misplaced");
        let error = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--entry-bind",
                "127.0.0.1:7738",
            ],
            &[],
        )
        .expect_err("entry flag on a node");
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");

        let error = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--subkey-key-file",
                "/tmp/key",
            ],
            &[],
        )
        .expect_err("subkey flag on a node");
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");

        let error = parse(
            &[
                "--install",
                "/opt/s",
                "--data",
                dir.to_str().unwrap(),
                "--root-public-key-file",
                "/tmp/root.pub",
            ],
            &[],
        )
        .expect_err("root anchor flag on a node");
        assert!(matches!(error, ConfigError::Invalid { .. }), "{error}");
        assert_eq!(
            error.to_string(),
            "--root-public-key-file expects only with the hub role (--role hub, or role.json naming \"hub\"), got '(given)'"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_hub_root_anchor_file_is_read_from_the_role_file_and_resolved_under_data() {
        let dir = role_dir("root-anchor");
        write_role(
            &dir,
            r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["console.example"]},"control":{"subkey_key_file":"secrets/epoch-1.seed","subkey_certificate_file":"secrets/epoch-1.cert.json","root_public_key_file":"secrets/root.pub","min_epoch":1}}"#,
        );
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("the role file names a root anchor");
        assert_eq!(
            config.role.control.root_anchor_path(&dir),
            Some(dir.join("secrets/root.pub")),
            "a relative anchor path resolves under <data>"
        );
        // An absolute path stays absolute.
        write_role(
            &dir,
            r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["console.example"]},"control":{"root_public_key_file":"/etc/summrise/root.pub"}}"#,
        );
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("an absolute anchor path");
        assert_eq!(
            config.role.control.root_anchor_path(&dir),
            Some(PathBuf::from("/etc/summrise/root.pub"))
        );
        // An empty anchor path is a malformed role file, not "no anchor".
        write_role(
            &dir,
            r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["console.example"]},"control":{"root_public_key_file":"  "}}"#,
        );
        let error = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect_err("an empty anchor path refuses");
        assert!(matches!(error, ConfigError::RoleFile { .. }), "{error}");
        assert!(
            error.to_string().contains("root_public_key_file"),
            "{error}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_hub_operator_token_file_is_relative_under_data_and_defaults_to_secrets() {
        let dir = role_dir("operator-token");
        // Omitted: the canonical deployment path, never the old `<data>/operator.token`.
        write_role(&dir, hub_json());
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("hub without operator_token_file");
        assert_eq!(config.role.control.operator_token_file, None);
        assert_eq!(
            config.role.control.operator_token_path(&dir),
            dir.join("secrets/operator.token")
        );

        // Named: resolved relative to <data>.
        write_role(
            &dir,
            r#"{"role":"hub","entry":{"bind":"127.0.0.1:7736","allowed_hosts":["console.example"]},"control":{"operator_token_file":"secrets/operator.token","min_epoch":1}}"#,
        );
        let config = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect("hub with a named operator token");
        assert_eq!(
            config.role.control.operator_token_file,
            Some(PathBuf::from("secrets/operator.token"))
        );
        assert_eq!(
            config.role.control.operator_token_path(&dir),
            dir.join("secrets/operator.token")
        );

        // Absolute, parent-escaping, empty and in-control-store paths all refuse by name.
        for bad in [
            "/etc/summrise/operator.token",
            "../operator.token",
            "secrets/../operator.token",
            "control/operator.token",
            "  ",
        ] {
            write_role(
                &dir,
                &format!(
                    r#"{{"role":"hub","entry":{{"allowed_hosts":["h"]}},"control":{{"operator_token_file":"{bad}"}}}}"#
                ),
            );
            let error = parse(
                &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
                &[],
            )
            .expect_err(bad);
            assert!(
                matches!(error, ConfigError::RoleFile { .. }),
                "{bad}: {error}"
            );
            assert!(
                error.to_string().contains("operator_token_file"),
                "{bad}: {error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_hub_with_no_allowed_hosts_or_a_bad_store_dir_refuses() {
        let dir = role_dir("hosts");
        write_role(
            &dir,
            r#"{"role":"hub","entry":{"bind":"127.0.0.1:7738"},"control":{}}"#,
        );
        let error = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect_err("no hosts");
        assert!(error.to_string().contains("allowed_hosts"), "{error}");

        for store_dir in ["/etc", "../outside", "a/../../b", ""] {
            write_role(
                &dir,
                &format!(
                    r#"{{"role":"hub","entry":{{"allowed_hosts":["h"]}},"control":{{"store_dir":"{store_dir}"}}}}"#
                ),
            );
            let error = parse(
                &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
                &[],
            )
            .expect_err(store_dir);
            assert!(
                matches!(error, ConfigError::RoleFile { .. }),
                "{store_dir}: {error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_role_file_must_be_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = role_dir("private");
        write_role(&dir, hub_json());
        let path = dir.join(ROLE_FILE);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let error = parse(
            &["--install", "/opt/s", "--data", dir.to_str().unwrap()],
            &[],
        )
        .expect_err("loose mode");
        assert!(error.to_string().contains("0600"), "{error}");
    }
}
