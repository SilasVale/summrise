//! The ACL this crate builds: a SID, two ACEs and the wide path they are set on.
//!
//! Split out of the crate root as a pure move; the root keeps the storage types and imports
//! these helpers back.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{FALSE, PSID};
use windows_sys::Win32::Security::{
    AddAccessAllowedAceEx, CreateWellKnownSid, InitializeAcl, ACL, ACL_REVISION,
    CONTAINER_INHERIT_ACE, OBJECT_INHERIT_ACE, WELL_KNOWN_SID_TYPE,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;

use super::{AclStorage, SidStorage, ACL_STORAGE_BYTES, MAX_SID_SIZE};

pub(super) fn create_sid(kind: WELL_KNOWN_SID_TYPE) -> Result<SidStorage, String> {
    let mut sid = SidStorage([0; MAX_SID_SIZE]);
    let mut size = MAX_SID_SIZE as u32;
    // SAFETY: `sid.0` is a 68-byte (SECURITY_MAX_SID_SIZE), DWORD-aligned buffer and `size` starts
    // at its length, as the call expects; a NULL domain SID is documented as allowed for a
    // well-known SID, and `kind` is a valid enum value.
    if unsafe { CreateWellKnownSid(kind, ptr::null_mut(), sid.0.as_mut_ptr() as PSID, &mut size) }
        == FALSE
    {
        return Err(format!(
            "CreateWellKnownSid failed: {}",
            io::Error::last_os_error()
        ));
    }
    Ok(sid)
}

pub(super) fn build_acl(
    system: &SidStorage,
    administrators: &SidStorage,
    directory: bool,
) -> Result<AclStorage, String> {
    let mut acl = AclStorage([0; ACL_STORAGE_BYTES]);
    // SAFETY: `acl.0` is 1024 bytes of DWORD-aligned storage (what the ACL functions require) and
    // the length passed is exactly its size; InitializeAcl only writes within that buffer.
    if unsafe {
        InitializeAcl(
            acl.0.as_mut_ptr() as *mut ACL,
            ACL_STORAGE_BYTES as u32,
            ACL_REVISION,
        )
    } == FALSE
    {
        return Err(format!(
            "InitializeAcl failed: {}",
            io::Error::last_os_error()
        ));
    }

    // A directory's ACEs must be inheritable; without these flags a file created inside a protected
    // directory would get no DACL at all, which is the opposite of protection.
    let flags = if directory {
        OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
    } else {
        0
    };
    for sid in [system, administrators] {
        // SAFETY: `acl` was initialized above with room for two ACEs in 1024 bytes; `sid.0` is a
        // valid SID from `create_sid`, and the call only reads it while copying the ACE into `acl`.
        if unsafe {
            AddAccessAllowedAceEx(
                acl.0.as_mut_ptr() as *mut ACL,
                ACL_REVISION,
                flags,
                FILE_ALL_ACCESS,
                sid.0.as_ptr() as PSID,
            )
        } == FALSE
        {
            return Err(format!(
                "AddAccessAllowedAceEx failed: {}",
                io::Error::last_os_error()
            ));
        }
    }
    Ok(acl)
}

pub(super) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
