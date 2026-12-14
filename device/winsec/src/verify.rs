//! The read-back: what the object's DACL says after the write, and the refusal when it is not ours.
//!
//! Split out of the crate root as a pure move; the root re-exports [`verify`] and calls
//! `verify_against` after protecting.

use std::ffi::c_void;
use std::io;
use std::mem::{size_of, zeroed};
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{LocalFree, FALSE, HLOCAL, PSID};
use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
use windows_sys::Win32::Security::{
    AclSizeInformation, EqualSid, GetAce, GetAclInformation, GetSecurityDescriptorDacl,
    WinBuiltinAdministratorsSid, WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
};
use windows_sys::Win32::System::SystemServices::ACCESS_ALLOWED_ACE_TYPE;

use super::{create_sid, wide, SidStorage};

/// Read `path`'s DACL back and refuse it unless SYSTEM and Administrators are the only principals.
///
/// Both must appear, and no other ACE may appear: an allowed ACE for any third principal (Users,
/// Everyone, the interactive user's own SID) is a refusal, as is a deny/audit ACE this code did not
/// write. A missing DACL — which grants everyone full control — is a refusal too. This is the check
/// [`protect_file`] and [`protect_dir`] run after hardening, exposed so a reader can refuse a file
/// that was copied or restored without protection.
pub fn verify(path: &Path) -> Result<(), String> {
    let system =
        create_sid(WinLocalSystemSid).map_err(|error| format!("{}: {error}", path.display()))?;
    let administrators = create_sid(WinBuiltinAdministratorsSid)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    verify_against(path, &system, &administrators)
}

pub(super) fn verify_against(
    path: &Path,
    system: &SidStorage,
    administrators: &SidStorage,
) -> Result<(), String> {
    let wide = wide(path);
    let mut dacl: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: `wide` is a NUL-terminated UTF-16 buffer, and `dacl`/`descriptor` are live locals the
    // call writes; on success `descriptor` is a LocalAlloc'd descriptor (freed below with
    // `LocalFree`) and `dacl` points into it, so both outlive every read that follows.
    let status = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(format!(
            "cannot read the DACL of {}: {}",
            path.display(),
            io::Error::from_raw_os_error(status as i32)
        ));
    }

    // The descriptor is allocated by the call above and must be freed on every path, including the
    // refusals. The closure keeps the checks readable and the free in one place.
    let checked = (|| {
        let mut present = 0;
        let mut defaulted = 0;
        // SAFETY: `descriptor` is the live descriptor returned above; the three out-pointers are
        // valid locals, and any DACL reported is owned by `descriptor`, which outlives its uses.
        if unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) }
            == FALSE
        {
            return Err(format!(
                "cannot read the DACL of {}: {}",
                path.display(),
                io::Error::last_os_error()
            ));
        }
        if present == FALSE || dacl.is_null() {
            return Err(format!(
                "{} has no DACL, which grants everyone full control",
                path.display()
            ));
        }

        // SAFETY: `ACL_SIZE_INFORMATION` is plain-old-data (integers only, no invalid bit pattern),
        // so an all-zero value is valid and is overwritten by the call below.
        let mut information: ACL_SIZE_INFORMATION = unsafe { zeroed() };
        // SAFETY: `dacl` is non-null and is the DACL inside the live descriptor; `information` is a
        // live local and the byte length passed matches its type, as does the AclSizeInformation
        // class.
        if unsafe {
            GetAclInformation(
                dacl,
                &mut information as *mut ACL_SIZE_INFORMATION as *mut c_void,
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == FALSE
        {
            return Err(format!(
                "cannot read the DACL of {}: {}",
                path.display(),
                io::Error::last_os_error()
            ));
        }

        let mut saw_system = false;
        let mut saw_administrators = false;
        for index in 0..information.AceCount {
            let mut ace: *mut c_void = ptr::null_mut();
            // SAFETY: `dacl` is the live DACL and `index` is below the AceCount just read from it;
            // `ace` is a live out-pointer and any ACE it returns points into `dacl`.
            if unsafe { GetAce(dacl, index, &mut ace) } == FALSE {
                return Err(format!(
                    "cannot read ACE {index} of {}: {}",
                    path.display(),
                    io::Error::last_os_error()
                ));
            }
            // SAFETY: `ace` points at an ACE inside the live DACL, which begins with an ACE_HEADER
            // at the ACE's DWORD alignment; the shared reference is read-only and lives no longer
            // than `descriptor`.
            let header = unsafe { &*(ace as *const ACE_HEADER) };
            if u32::from(header.AceType) != ACCESS_ALLOWED_ACE_TYPE {
                return Err(format!(
                    "{} has a DACL entry that is not an allow ACE; refusing it",
                    path.display()
                ));
            }
            // SAFETY: the header read above said this ACE's type is ACCESS_ALLOWED_ACE_TYPE, so the
            // ACE is an ACCESS_ALLOWED_ACE (its header is the common prefix) inside the live DACL;
            // the shared reference is read-only.
            let allowed = unsafe { &*(ace as *const ACCESS_ALLOWED_ACE) };
            let sid = &allowed.SidStart as *const u32 as PSID;
            // SAFETY: `sid` points at the ACE's SidStart, a valid SID inside the live ACE, and
            // `system.0` holds a SID that CreateWellKnownSid filled successfully (a failed creation
            // returned before this function was called); EqualSid only reads both.
            let is_system = unsafe { EqualSid(sid, system.0.as_ptr() as PSID) } != FALSE;
            // SAFETY: as above, with `administrators.0`, also a SID filled by a checked
            // CreateWellKnownSid call.
            let is_administrators =
                unsafe { EqualSid(sid, administrators.0.as_ptr() as PSID) } != FALSE;
            if is_system {
                saw_system = true;
            } else if is_administrators {
                saw_administrators = true;
            } else {
                return Err(format!(
                    "{} allows a principal other than SYSTEM or BUILTIN\\Administrators; \
                     refusing it",
                    path.display()
                ));
            }
        }

        if !saw_system || !saw_administrators {
            return Err(format!(
                "{} does not grant full control to both SYSTEM and \
                 BUILTIN\\Administrators; refusing it",
                path.display()
            ));
        }
        Ok(())
    })();

    // SAFETY: `descriptor` is the pointer GetNamedSecurityInfoW allocated with LocalAlloc on the
    // success path, the only path that reaches here; it is freed exactly once, after every read.
    // `HLOCAL` is the same opaque handle the allocator returned.
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    checked
}
