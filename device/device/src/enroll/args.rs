//! The console link file, the private write, and the `--enroll` argument parser.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::config::{merge_mesh_delivery, MeshDelivery};
use crate::fsutil;

use super::{parse_console_url, EnrollError, EnrollInvocation};

/// Read `<data>/console.json`, or an empty map when the file does not exist.
pub(super) fn read_console_link(path: &Path) -> Result<Map<String, Value>, EnrollError> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| EnrollError::ConsoleFile {
            path: path.to_path_buf(),
            detail: error.to_string(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(EnrollError::ConsoleFile {
            path: path.to_path_buf(),
            detail: error.to_string(),
        }),
    }
}

/// Merge the console half into an already-read link, keeping every other field (the mesh's),
/// and apply a delivered mesh record if the answer carried one.
pub(super) fn merge_console_link(
    mut link: Map<String, Value>,
    console_url: &str,
    allow_plaintext: bool,
    token_path: &Path,
    path: &Path,
    mesh: Option<&MeshDelivery>,
) -> Result<Vec<u8>, EnrollError> {
    link.insert(
        "url".to_owned(),
        Value::String(console_url.trim().to_owned()),
    );
    // The runtime refuses a plaintext channel to another machine unless the file says so; the flag
    // the operator gave enrollment is the one that carries over, not a second decision.
    if allow_plaintext {
        link.insert("allow_plaintext".to_owned(), Value::Bool(true));
    }
    link.insert(
        "token_file".to_owned(),
        Value::String(token_path.to_string_lossy().into_owned()),
    );
    merge_mesh_delivery(&mut link, mesh).map_err(|detail| EnrollError::ConsoleFile {
        path: path.to_path_buf(),
        detail,
    })?;
    serde_json::to_vec(&Value::Object(link)).map_err(|error| EnrollError::ConsoleFile {
        path: path.to_path_buf(),
        detail: format!("cannot encode the link: {error}"),
    })
}

/// Write `bytes` to `path` through a random temporary sibling and a rename, owner-only on Unix.
pub(super) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), EnrollError> {
    // The temporary is created 0600 (Unix), not chmodded after: the token is a credential even
    // under its temporary name, and the rename carries the mode to the destination.
    let (temporary, mut file) =
        fsutil::create_new_sibling_private(path).map_err(|source| EnrollError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    // Windows: protect the temporary before the secret is written, so the token is never readable
    // under the inherited DACL even for the instant it carries the temporary name. The rename
    // carries the descriptor to the destination; the explicit protect below proves the final path.
    #[cfg(windows)]
    if let Err(detail) = summrise_winsec::protect_file(&temporary) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(EnrollError::Protect {
            path: path.to_path_buf(),
            detail,
        });
    }
    if let Err(source) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(EnrollError::Write {
            path: path.to_path_buf(),
            source,
        });
    }
    drop(file);
    if let Err(source) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(EnrollError::Write {
            path: path.to_path_buf(),
            source,
        });
    }
    #[cfg(windows)]
    summrise_winsec::protect_file(path).map_err(|detail| EnrollError::Protect {
        path: path.to_path_buf(),
        detail,
    })?;
    Ok(())
}

/// Whether `text` is exactly 64 hex characters.
pub(super) fn is_hex_64(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Parse the arguments after `--enroll`.
///
/// `<data>` comes from `--data`, then `SUMMRISE_DATA`, then `<install>/data`, where `<install>` is
/// `--install`, `SUMMRISE_INSTALL`, or the directory this binary lives in. That is the launcher's
/// own default, so an installed `summrise-device --enroll <url> <code>` needs no path flags.
pub(crate) fn parse_enroll_args(args: &[OsString]) -> Result<EnrollInvocation, EnrollError> {
    let mut url = None;
    let mut code = None;
    let mut data = None;
    let mut install = None;
    let mut force = false;
    let mut allow_plaintext = false;

    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.to_str() {
            Some("--data") => {
                let value = arguments.next().ok_or(EnrollError::Usage)?;
                data = Some(PathBuf::from(value));
            }
            Some("--install") => {
                let value = arguments.next().ok_or(EnrollError::Usage)?;
                install = Some(PathBuf::from(value));
            }
            Some("--force") => force = true,
            Some("--allow-plaintext") => allow_plaintext = true,
            Some(flag) if flag.starts_with("--") => return Err(EnrollError::Usage),
            _ => {
                let text = argument.to_str().ok_or(EnrollError::Usage)?;
                if url.is_none() {
                    url = Some(text.to_owned());
                } else if code.is_none() {
                    code = Some(text.to_owned());
                } else {
                    return Err(EnrollError::Usage);
                }
            }
        }
    }

    let console_url = url.ok_or(EnrollError::Usage)?.trim().to_owned();
    let code = code.ok_or(EnrollError::Usage)?;
    if code.is_empty() {
        return Err(EnrollError::Usage);
    }
    parse_console_url(&console_url, allow_plaintext)?;

    let data = data
        .or_else(|| std::env::var_os("SUMMRISE_DATA").map(PathBuf::from))
        .or_else(|| {
            install
                .or_else(|| std::env::var_os("SUMMRISE_INSTALL").map(PathBuf::from))
                .or_else(|| {
                    std::env::current_exe()
                        .ok()
                        .and_then(|exe| exe.parent().map(Path::to_path_buf))
                })
                .map(|install| install.join("data"))
        })
        .ok_or(EnrollError::Usage)?;

    Ok(EnrollInvocation {
        console_url,
        code,
        data,
        force,
        allow_plaintext,
    })
}
