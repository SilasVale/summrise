//! The protect call: set the DACL, then read it back.
//!
//! Split out of the crate root as a pure move; the public entry points call it and it calls
//! the ACL builder and the read-back.

use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    WinBuiltinAdministratorsSid, WinLocalSystemSid, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION,
};

use super::{build_acl, create_sid, verify_against, wide};

pub(super) fn protect(path: &Path, directory: bool) -> Result<(), String> {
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
