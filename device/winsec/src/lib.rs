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

use std::path::Path;

mod acl;
mod protect;
mod storage;
mod verify;

use acl::{build_acl, create_sid, wide};
use protect::protect;
use storage::{AclStorage, SidStorage, ACL_STORAGE_BYTES, MAX_SID_SIZE};

pub use verify::verify;
use verify::verify_against;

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

#[cfg(test)]
mod tests;
