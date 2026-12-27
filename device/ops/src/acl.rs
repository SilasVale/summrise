//! ACL read and the two packed DACL profiles, through Win32 security APIs (never `icacls`).
//!
//! - `helper-pointers` replaces `%APPDATA%\SummriseHelper`'s DACL with a **protected** one:
//!   SYSTEM full, Administrators full, Users read+execute, all `(OI)(CI)`.
//! - `desktop-read` writes an **unprotected** DACL on `<install>\desktop` granting Users `(OI)(CI)(RX)`
//!   alongside SYSTEM and Administrators full control, so children inherit the read/execute grant
//!   while the parent's inheritable entries still apply.
//!
//! `acl read` returns the SDDL (owner, group, DACL); reading the SACL would need `SeSecurityPrivilege`
//! and is intentionally not part of the report.

use std::path::Path;

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// The packed ACL profiles the installer and runtime use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum AclProfile {
    HelperPointers,
    DesktopRead,
}

impl AclProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            AclProfile::HelperPointers => "helper-pointers",
            AclProfile::DesktopRead => "desktop-read",
        }
    }
}

/// `acl read --path PATH`: the SDDL string for the path's owner, group and DACL.
pub fn read(path: &Path) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::read(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(CliError::unsupported("acl read"))
    }
}

/// `acl apply --path PATH --profile helper-pointers|desktop-read`.
pub fn apply(path: &Path, profile: AclProfile) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::apply(path, profile)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, profile);
        Err(CliError::unsupported("acl apply"))
    }
}

/// The SDDL for `inspect`'s `data.sddl`; an error becomes the caller's fallback string.
pub fn read_sddl(path: &Path) -> Result<String, String> {
    #[cfg(windows)]
    {
        windows_impl::read_sddl(path).map_err(|error| error.message)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("unsupported_platform".to_owned())
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::ptr;

    use serde_json::json;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{LocalFree, HLOCAL, WIN32_ERROR};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW,
        SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows::Win32::Security::{
        AddAccessAllowedAceEx, CreateWellKnownSid, InitializeAcl, WinBuiltinAdministratorsSid,
        WinBuiltinUsersSid, WinLocalSystemSid, ACL, ACL_REVISION, DACL_SECURITY_INFORMATION,
        GROUP_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT, UNPROTECTED_DACL_SECURITY_INFORMATION,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_ALL_ACCESS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    };

    use crate::error::ok;

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn win32_error(context: &str, error: WIN32_ERROR, path: &Path) -> CliError {
        let code = error.0;
        let message = format!(
            "{context} {}: {} (Win32 {code})",
            path.display(),
            std::io::Error::from_raw_os_error(code as i32)
        );
        match code {
            2 | 3 => CliError::refused("not_found", message),
            5 => CliError::refused("access_denied", format!("{message}; elevation is required")),
            _ => CliError::failure("acl_error", message),
        }
    }

    pub(super) fn read_sddl(path: &Path) -> CliResult<String> {
        let wide = wide_null(&path.to_string_lossy());
        let information =
            OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
        let mut descriptor = PSECURITY_DESCRIPTOR(ptr::null_mut());
        let status = unsafe {
            GetNamedSecurityInfoW(
                PCWSTR::from_raw(wide.as_ptr()),
                SE_FILE_OBJECT,
                information,
                None,
                None,
                None,
                None,
                &mut descriptor,
            )
        };
        if status.0 != 0 {
            return Err(win32_error("GetNamedSecurityInfoW", status, path));
        }
        let mut sddl = PWSTR::null();
        let convert = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                information,
                &mut sddl,
                None,
            )
        };
        unsafe {
            LocalFree(Some(HLOCAL(descriptor.0)));
        }
        match convert {
            Ok(()) => {
                let text = unsafe { sddl.to_string() }.unwrap_or_default();
                unsafe {
                    LocalFree(Some(HLOCAL(sddl.0 as *mut core::ffi::c_void)));
                }
                Ok(text)
            }
            Err(error) => Err(CliError::failure(
                "acl_error",
                format!("ConvertSecurityDescriptorToStringSecurityDescriptorW: {error}"),
            )),
        }
    }

    pub(super) fn read(path: &Path) -> CliResult<Value> {
        let sddl = read_sddl(path)?;
        Ok(ok(json!({
            "path": path.to_string_lossy(),
            "sddl": sddl,
        })))
    }

    /// A well-known SID in a fixed 68-byte (SECURITY_MAX_SID_SIZE) buffer.
    struct WellKnownSid {
        storage: [u8; SECURITY_MAX_SID_SIZE as usize],
    }

    impl WellKnownSid {
        fn new(kind: windows::Win32::Security::WELL_KNOWN_SID_TYPE) -> CliResult<Self> {
            let mut storage = [0u8; SECURITY_MAX_SID_SIZE as usize];
            let mut size = SECURITY_MAX_SID_SIZE;
            unsafe {
                CreateWellKnownSid(
                    kind,
                    None,
                    Some(PSID(storage.as_mut_ptr() as *mut core::ffi::c_void)),
                    &mut size,
                )
            }
            .map_err(|error| {
                CliError::failure("acl_error", format!("CreateWellKnownSid: {error}"))
            })?;
            Ok(WellKnownSid { storage })
        }

        fn as_psid(&self) -> PSID {
            PSID(self.storage.as_ptr() as *mut core::ffi::c_void)
        }
    }

    /// DWORD-aligned storage for an ACL with room for three ACEs (three well-known SIDs fit in
    /// well under 256 bytes; 512 is generous and stack-independent through a Vec).
    fn acl_storage() -> Vec<u32> {
        vec![0u32; 512 / 4]
    }

    fn build_profile_acl() -> CliResult<Vec<u32>> {
        let system = WellKnownSid::new(WinLocalSystemSid)?;
        let administrators = WellKnownSid::new(WinBuiltinAdministratorsSid)?;
        let users = WellKnownSid::new(WinBuiltinUsersSid)?;
        let mut storage = acl_storage();
        let acl = storage.as_mut_ptr() as *mut ACL;
        let bytes = (storage.len() * 4) as u32;
        unsafe {
            InitializeAcl(acl, bytes, ACL_REVISION).map_err(|error| {
                CliError::failure("acl_error", format!("InitializeAcl: {error}"))
            })?;
        }
        let inherit = SUB_CONTAINERS_AND_OBJECTS_INHERIT;
        let full = FILE_ALL_ACCESS.0;
        let read_execute = FILE_GENERIC_READ.0 | FILE_GENERIC_EXECUTE.0;
        for (sid, access) in [
            (&system, full),
            (&administrators, full),
            (&users, read_execute),
        ] {
            unsafe { AddAccessAllowedAceEx(acl, ACL_REVISION, inherit, access, sid.as_psid()) }
                .map_err(|error| {
                    CliError::failure("acl_error", format!("AddAccessAllowedAceEx: {error}"))
                })?;
        }
        Ok(storage)
    }

    pub(super) fn apply(path: &Path, profile: AclProfile) -> CliResult<Value> {
        match std::fs::metadata(path) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(CliError::refused(
                        "not_a_directory",
                        format!(
                            "{} is not a directory; acl apply only targets directories",
                            path.display()
                        ),
                    ));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(CliError::refused(
                    "not_found",
                    format!("{} does not exist", path.display()),
                ));
            }
            Err(error) => {
                return Err(CliError::failure(
                    "acl_error",
                    format!("cannot stat {}: {error}", path.display()),
                ));
            }
        }
        let storage = build_profile_acl()?;
        let acl = storage.as_ptr() as *const ACL;
        let wide = wide_null(&path.to_string_lossy());
        let information = match profile {
            AclProfile::HelperPointers => {
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION
            }
            AclProfile::DesktopRead => {
                DACL_SECURITY_INFORMATION | UNPROTECTED_DACL_SECURITY_INFORMATION
            }
        };
        let status = unsafe {
            SetNamedSecurityInfoW(
                PCWSTR::from_raw(wide.as_ptr()),
                SE_FILE_OBJECT,
                information,
                None,
                None,
                Some(acl),
                None,
            )
        };
        if status.0 != 0 {
            return Err(win32_error("SetNamedSecurityInfoW", status, path));
        }
        // Read the descriptor back: a set is a request, the read-back is the fact.
        let sddl = read_sddl(path)?;
        Ok(ok(json!({
            "path": path.to_string_lossy(),
            "profile": profile.as_str(),
            "sddl": sddl,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_are_the_cli_spellings() {
        assert_eq!(AclProfile::HelperPointers.as_str(), "helper-pointers");
        assert_eq!(AclProfile::DesktopRead.as_str(), "desktop-read");
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_acl_is_unsupported() {
        let error = read(Path::new("/tmp")).unwrap_err();
        assert_eq!(error.code, "unsupported_platform");
        assert_eq!(error.exit, 4);
        let error = apply(Path::new("/tmp"), AclProfile::DesktopRead).unwrap_err();
        assert_eq!(error.exit, 4);
    }
}
