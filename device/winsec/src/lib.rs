//! The DACL the device's secrets live under on Windows.
//!
//! `<data>/token` (the install token), `<data>/identity.key` (the mesh private key) and
//! `<data>/console-token.json` (the console channel token) are credentials. On Unix they are created
//! 0600; on Windows a mode does not exist and a file inherits whatever DACL its directory carries.
//! The launcher used to protect only `<data>/token`; the other two inherited `<data>`'s ACL, which on
//! a fresh `D:\Summrise` is not something this code set or checked (review C1).
//!
//! This crate is the one implementation of "SYSTEM and Administrators, nobody else". It installs a
//! protected DACL that grants `FILE_ALL_ACCESS` to exactly those two principals, and it **reads the
//! descriptor back** and refuses a path whose DACL allows any other principal or does not name both.
//! A directory is protected with inheritable ACEs, so a file created in it inherits the same two
//! principals — that is what makes protecting `<data>` at install cover the files written later.
//!
//! The read-back is the part that matters. `SetNamedSecurityInfoW` reports success for a descriptor
//! that is not the one this code intended (a redirector or a hostile parent can change what applies
//! after the call), so the only answer worth acting on is the one read from the object afterwards.

#![cfg(windows)]
#![allow(unsafe_code)]
// Every unsafe block below documents the Win32 invariant it relies on; keep it that way.
#![deny(clippy::undocumented_unsafe_blocks)]

use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    WinBuiltinAdministratorsSid, WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION,
};

mod acl;
mod verify;

use acl::{build_acl, create_sid, wide};

pub use verify::verify;
use verify::verify_against;

/// `SECURITY_MAX_SID_SIZE`: the documented upper bound on a SID that fits in a struct.
const MAX_SID_SIZE: usize = 68;

/// An ACL built for at most two ACEs fits inside this with room to spare; the Windows ACL functions
/// require DWORD alignment, which the `align(8)` supplies.
const ACL_STORAGE_BYTES: usize = 1024;

/// A SID copied into stack storage. The Win32 calls read it; nothing here returns it.
#[repr(C, align(4))]
struct SidStorage([u8; MAX_SID_SIZE]);

/// An ACL in stack storage, valid for the duration of one `SetNamedSecurityInfoW`.
#[repr(C, align(8))]
struct AclStorage([u8; ACL_STORAGE_BYTES]);

/// Replace `path`'s DACL with a protected one granting full control to SYSTEM and Administrators.
///
/// The file itself is the object: use this after the file exists and before the secret is written to
/// it. The returned error names the path; a path that cannot be read back is a refusal, never a
/// warning.
pub fn protect_file(path: &Path) -> Result<(), String> {
    protect(path, false)
}

/// Replace `path`'s DACL with a protected one granting full control to SYSTEM and Administrators,
/// with both ACEs inheritable by the files and directories created inside it.
///
/// Protecting the directory before its children exist is what gives a later file a safe DACL without
/// every writer having to remember to call [`protect_file`].
pub fn protect_dir(path: &Path) -> Result<(), String> {
    protect(path, true)
}

fn protect(path: &Path, directory: bool) -> Result<(), String> {
    let system =
        create_sid(WinLocalSystemSid).map_err(|error| format!("{}: {error}", path.display()))?;
    let administrators = create_sid(WinBuiltinAdministratorsSid)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let acl = build_acl(&system, &administrators, directory)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let wide = wide(path);

    // `PROTECTED_DACL_SECURITY_INFORMATION` stops the parent directory's inheritable entries from
    // applying to this object; the two ACEs below are then the whole DACL.
    // SAFETY: `wide` is a NUL-terminated UTF-16 buffer that outlives the call, and `acl` is a live
    // ACL in 1024-byte, DWORD-aligned storage whose two ACEs were built by `build_acl`; the DACL is
    // the only descriptor field passed (the others are NULL, which the API allows), and the call
    // only reads the ACL for the duration.
    let status = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl.0.as_ptr() as *const ACL,
            ptr::null(),
        )
    };
    if status != 0 {
        return Err(format!(
            "cannot set the DACL on {}: {}",
            path.display(),
            io::Error::from_raw_os_error(status as i32)
        ));
    }

    // The call above is a request, not a fact. The fact is what the object's descriptor says now.
    verify_against(path, &system, &administrators)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// A unique temp tree of this test's own. The parent directory is deliberately ordinary: the
    /// tests that prove a copy is refused need an object whose inherited DACL is not ours.
    struct TempTree(PathBuf);

    impl TempTree {
        fn new(label: &str) -> TempTree {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-winsec-{label}-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("the test tree is creatable");
            TempTree(path)
        }

        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// `icacls` is the operator-facing reader of the same descriptor this crate writes: the test
    /// asserts what an operator would see, not a second copy of the writer's assumptions.
    fn icacls(path: &Path) -> String {
        let output = Command::new("icacls")
            .arg(path)
            .output()
            .expect("icacls is an OS program");
        assert!(
            output.status.success(),
            "icacls {} failed: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// The descriptor shows both privileged principals with full control and no other principal.
    /// `icacls` prints a directory's inheritable ACEs as `(OI)(CI)(F)`, so `(F)` is the assertion,
    /// not the exact spacing around it.
    fn assert_system_and_administrators_only(path: &Path) {
        let text = icacls(path);
        let lower = text.to_ascii_lowercase();
        assert!(
            !lower.contains("builtin\\users"),
            "{} grants BUILTIN\\Users:\n{text}",
            path.display()
        );
        for principal in ["SYSTEM:", "BUILTIN\\Administrators:"] {
            let line = text
                .lines()
                .find(|line| line.contains(principal))
                .unwrap_or_else(|| panic!("{} has no {principal} entry:\n{text}", path.display()));
            assert!(
                line.contains("(F)"),
                "{}'s {principal} entry is not full control: {line}",
                path.display()
            );
        }
    }

    #[test]
    fn a_protected_file_grants_only_system_and_administrators() {
        let tree = TempTree::new("file");
        let path = tree.join("secret.txt");
        fs::write(&path, b"the secret").expect("the fixture is written");

        protect_file(&path).expect("a file this process owns is protectable");

        assert_system_and_administrators_only(&path);
        verify(&path).expect("the read-back agrees with what was written");
        assert_eq!(
            fs::read(&path).expect("the protected file is still readable by us"),
            b"the secret",
            "protecting a file does not change its bytes"
        );
    }

    #[test]
    fn a_protected_directory_grants_only_system_and_administrators_to_its_children() {
        let tree = TempTree::new("directory");
        let directory = tree.join("data");
        fs::create_dir(&directory).expect("the directory is creatable");

        protect_dir(&directory).expect("a directory this process owns is protectable");

        assert_system_and_administrators_only(&directory);
        verify(&directory).expect("the directory's own DACL reads back");

        // A file created *after* the directory was protected must inherit the safe DACL without its
        // writer calling protect_file at all. That inheritance is the launcher's install contract.
        let child = directory.join("later.key");
        fs::write(&child, b"minted later").expect("the child is creatable");
        assert_system_and_administrators_only(&child);
        verify(&child).expect("the child inherited SYSTEM and Administrators only");
    }

    #[test]
    fn protecting_twice_is_not_an_error_and_leaves_the_same_dacl() {
        let tree = TempTree::new("twice");
        let path = tree.join("secret.txt");
        fs::write(&path, b"the secret").expect("the fixture is written");

        protect_file(&path).expect("the first protection succeeds");
        protect_file(&path).expect("an already-protected file is protectable again");

        assert_system_and_administrators_only(&path);
        verify(&path).expect("the read-back still agrees");
    }

    #[test]
    fn a_file_copied_without_protection_is_refused_by_the_read_back() {
        let protected = TempTree::new("copy-source");
        let source = protected.join("console-token.json");
        fs::write(&source, br#"{"id":"00","token":"11"}"#).expect("the fixture is written");
        protect_file(&source).expect("the source is protected");

        // The destination lands under an ordinary temp directory, so a *new* file there inherits
        // that directory's DACL — exactly the state a restored backup or a hand copy is in. Writing
        // the bytes fresh (rather than `fs::copy`, which may carry the source's descriptor) makes
        // the fixture's protection the thing under test. `verify` must refuse it.
        let unprotected = TempTree::new("copy-destination");
        let copy = unprotected.join("console-token.json");
        fs::write(
            &copy,
            fs::read(&source).expect("the protected source is readable"),
        )
        .expect("the copy is writable");

        let error = verify(&copy).expect_err("an unprotected copy is refused");
        assert!(
            error.contains(&copy.display().to_string()),
            "the refusal names the path: {error}"
        );
    }

    #[test]
    fn protecting_a_file_protects_the_secret_from_the_first_byte() {
        // The writer protects the empty file before writing the bytes (identity, install token).
        // This pins the sequence: creating then protecting then writing leaves a protected file.
        let tree = TempTree::new("before-write");
        let path = tree.join("identity.key");
        fs::write(&path, b"").expect("the empty file is creatable");
        protect_file(&path).expect("the empty file is protectable");
        fs::write(&path, b"the seed the caller writes next").expect("the writer writes the seed");

        assert_system_and_administrators_only(&path);
        verify(&path).expect("the DACL survives the later write");
    }
}
