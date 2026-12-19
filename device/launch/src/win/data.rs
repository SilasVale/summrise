//! The install's data directory and its root token: harden `<data>`, mint `<data>/token` once,
//! and draw the token bytes from the OS CSPRNG.
//!
//! Extracted from `win.rs`. `ensure_install_token` keeps the parent's reach through
//! `pub(super)`; the install path calls it.

use super::*;

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// Data layout migration host
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// The Windows facts [`migrate_data_dir`] needs: free bytes on the target volume and the
/// SYSTEM/Administrators-only DACL on the staging directory before any copied credential lands.
pub(super) struct WindowsDataHost;

impl DataMigrationHost for WindowsDataHost {
    fn available_space(&self, path: &Path) -> Result<u64, String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free_available: u64 = 0;
        // SAFETY: `wide` is a live NUL-terminated UTF-16 path, and `free_available` is a valid
        // out-pointer for the one value this call asks for; the other two out-pointers are NULL,
        // which GetDiskFreeSpaceExW documents as optional.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!(
                "cannot read free space for {}: {}",
                path.display(),
                io::Error::last_os_error()
            ));
        }
        Ok(free_available)
    }

    fn protect_staging_dir(&self, path: &Path) -> Result<(), String> {
        summrise_winsec::protect_dir(path).map_err(|error| {
            format!(
                "cannot protect the migration staging directory {} ({error}); refusing to copy \
                 device data under an unprotected directory",
                path.display()
            )
        })
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────────
// The install token (review I9)
// ─────────────────────────────────────────────────────────────────────────────────────────────────

/// Harden `<data>` so every file written under it inherits a safe DACL.
///
/// On Windows a file's protection is its parent's inheritable ACEs unless someone replaces the child's
/// DACL. The install token, `identity.key` and `console-token.json` are all credentials written under
/// `<data>`, so the directory itself is protected with inheritable SYSTEM/Administrators ACEs before
/// any of them is created (review C1). The read-back inside `protect_dir` is what makes a failure
/// here a refusal rather than a warning.
pub(super) fn protect_data_dir(data: &Path) -> Result<(), String> {
    fs::create_dir_all(data).map_err(|error| {
        format!(
            "cannot create the data directory {}: {error}",
            data.display()
        )
    })?;
    summrise_winsec::protect_dir(data).map_err(|error| {
        format!(
            "cannot protect the data directory {} ({error}); refusing to install under an \
             unprotected directory",
            data.display()
        )
    })
}

/// Mint `<data>/token` once and protect it, or leave an existing token exactly alone.
///
/// The file is the root of the `Owner` subject. It is 32 CSPRNG bytes as 64 lower-hex characters and
/// a newline, created with `create_new` so two concurrent installers cannot both mint, and its DACL
/// is replaced with a protected one that grants full control only to SYSTEM and Administrators. If
/// anything after creation fails the file is removed, because an install that leaves an unprotected
/// token behind fails the security model rather than papering over it.
///
/// `<data>` is hardened even when the token already exists: the installer is the one place that runs
/// on every install and upgrade, and the files enrollment writes later must inherit a safe DACL.
pub(super) fn ensure_install_token(data: &Path) -> Result<bool, String> {
    let path = install_token(data);
    protect_data_dir(data)?;
    match token_action(path.exists()) {
        TokenAction::Keep => Ok(false),
        TokenAction::Create => {
            let mut bytes = [0u8; TOKEN_BYTES];
            random_token_bytes(&mut bytes)?;
            let text = token_text(&bytes);
            let mut file = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => file,
                // Another installer won the race between `exists` and `create_new`: its token is
                // the install token, and the contract is to leave an existing token alone.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
                Err(error) => {
                    return Err(format!("cannot create {}: {error}", path.display()));
                }
            };
            // Protect the empty file before the secret is written, so a crash can at worst leave an
            // empty protected token (a fail-closed 401), never readable key material under the
            // directory's inherited DACL.
            if let Err(error) = summrise_winsec::protect_file(&path) {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(format!(
                    "cannot protect {} ({error}); refusing to install an unprotected token",
                    path.display()
                ));
            }
            if let Err(error) = file
                .write_all(text.as_bytes())
                .and_then(|()| file.sync_all())
            {
                let _ = fs::remove_file(&path);
                return Err(format!("cannot write {}: {error}", path.display()));
            }
            drop(file);
            Ok(true)
        }
    }
}

/// 32 bytes from the OS CSPRNG. `BCryptGenRandom` with the system-preferred RNG needs no algorithm
/// handle and is the documented Win32 primitive for this.
pub(super) fn random_token_bytes(bytes: &mut [u8; TOKEN_BYTES]) -> Result<(), String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    };

    // SAFETY: with BCRYPT_USE_SYSTEM_PREFERRED_RNG the algorithm handle must be NULL (documented),
    // and `bytes` is a live 32-byte array whose pointer and length match.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!(
            "BCryptGenRandom failed (NTSTATUS 0x{status:08x}); refusing to mint a weak token"
        ))
    }
}
