//! `trust verify`: Authenticode verification through `WinVerifyTrust` plus the signer subject.
//!
//! Replaces `Get-AuthenticodeSignature`: the WinTrust policy is `WINTRUST_ACTION_GENERIC_VERIFY_V2`
//! with no UI, no network revocation check (the device may be offline), and the signer certificate
//! is read from the provider state data (`WTHelperProvDataFromStateData` ->
//! `WTHelperGetProvSignerFromChain` -> `WTHelperGetProvCertFromChain`). A file is `Valid` only when
//! WinVerifyTrust says so **and** its signer subject contains the requested text (case-insensitive,
//! like the old PowerShell `-like` check). Exit 3 when any file failed.

use std::path::PathBuf;

use serde_json::Value;

use crate::error::{CliError, CliResult};

/// `trust verify --file PATH [--file PATH]... --subject-contains TEXT`.
pub fn verify(files: &[PathBuf], subject_contains: &str) -> CliResult<Value> {
    #[cfg(windows)]
    {
        windows_impl::verify(files, subject_contains)
    }
    #[cfg(not(windows))]
    {
        let _ = (files, subject_contains);
        Err(CliError::unsupported("trust verify"))
    }
}

/// Map a WinVerifyTrust failure code to the PowerShell-style status names the old scripts knew.
/// Pure and tested on every platform.
pub fn status_name_for_code(code: i32) -> &'static str {
    match code as u32 {
        0x800B_0100 => "NotSigned",
        0x800B_0109 | 0x800B_010A | 0x800B_010B | 0x800B_0111 => "NotTrusted",
        0x8009_6010 => "HashMismatch",
        0x800B_0003 | 0x800B_0004 => "NotSupportedFileFormat",
        _ => "UnknownError",
    }
}

/// The signer subject match: contains, case-insensitive.
pub fn subject_matches(signer: &str, requested: &str) -> bool {
    signer.to_lowercase().contains(&requested.to_lowercase())
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use std::ptr;

    use serde_json::json;
    use windows::core::{HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE,
        WTD_REVOCATION_CHECK_NONE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY,
        WTD_UICONTEXT_EXECUTE, WTD_UI_NONE,
    };

    use crate::error::ok;

    fn wide_null(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Read the signer subject from a WinVerifyTrust state handle, if the provider exposed one.
    pub(crate) fn signer_subject(state: HANDLE) -> Option<String> {
        if state.0.is_null() {
            return None;
        }
        unsafe {
            let provider = WTHelperProvDataFromStateData(state);
            if provider.is_null() {
                return None;
            }
            let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
            if signer.is_null() {
                return None;
            }
            let provider_cert = WTHelperGetProvCertFromChain(signer, 0);
            if provider_cert.is_null() {
                return None;
            }
            let cert = (*provider_cert).pCert;
            crate::cert::subject_of_cert_context(cert)
        }
    }

    /// Run WinVerifyTrust on one file, returning `(code, signer subject)` and closing the state.
    fn verify_file(path: &PathBuf) -> (i32, Option<String>) {
        let path_text = path.to_string_lossy().into_owned();
        let wide = wide_null(&path_text);
        let mut file_info = WINTRUST_FILE_INFO {
            cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
            pcwszFilePath: PCWSTR::from_raw(wide.as_ptr()),
            hFile: HANDLE::default(),
            pgKnownSubject: ptr::null_mut(),
        };
        let mut data = WINTRUST_DATA {
            cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
            pPolicyCallbackData: ptr::null_mut(),
            pSIPClientData: ptr::null_mut(),
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &mut file_info as *mut WINTRUST_FILE_INFO,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            hWVTStateData: HANDLE::default(),
            pwszURLReference: PWSTR::null(),
            dwProvFlags: WTD_REVOCATION_CHECK_NONE,
            dwUIContext: WTD_UICONTEXT_EXECUTE,
            pSignatureSettings: ptr::null_mut(),
        };
        let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
        let code = unsafe {
            WinVerifyTrust(
                HWND(ptr::null_mut()),
                &mut action,
                &mut data as *mut WINTRUST_DATA as *mut core::ffi::c_void,
            )
        };
        let signer = signer_subject(data.hWVTStateData);
        // Release the provider state regardless of the verdict.
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        unsafe {
            WinVerifyTrust(
                HWND(ptr::null_mut()),
                &mut action,
                &mut data as *mut WINTRUST_DATA as *mut core::ffi::c_void,
            );
        }
        (code, signer)
    }

    pub(super) fn verify(files: &[PathBuf], subject_contains: &str) -> CliResult<Value> {
        let mut verified: Vec<Value> = Vec::new();
        let mut failed: Vec<Value> = Vec::new();
        for file in files {
            let file_text = file.to_string_lossy().into_owned();
            match std::fs::metadata(file) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => {
                    failed.push(json!({
                        "file": file_text,
                        "status": "NotSupportedFileFormat",
                        "error": "not a regular file",
                    }));
                    continue;
                }
                Err(error) => {
                    failed.push(json!({
                        "file": file_text,
                        "status": "NotFound",
                        "error": format!("cannot read the file: {error}"),
                    }));
                    continue;
                }
            }
            let (code, signer) = verify_file(file);
            if code == 0 {
                match signer {
                    Some(signer) if subject_matches(&signer, subject_contains) => {
                        verified.push(json!({
                            "file": file_text,
                            "status": "Valid",
                            "signer": signer,
                        }));
                    }
                    Some(signer) => {
                        failed.push(json!({
                            "file": file_text,
                            "status": "SubjectMismatch",
                            "error": format!(
                                "the signer subject {signer:?} does not contain {subject_contains:?}"
                            ),
                            "signer": signer,
                        }));
                    }
                    None => {
                        failed.push(json!({
                            "file": file_text,
                            "status": "UnknownError",
                            "error": "the signature is valid but the signer subject could not be read",
                        }));
                    }
                }
            } else {
                let status = status_name_for_code(code);
                let mut entry = serde_json::Map::new();
                entry.insert("file".into(), json!(file_text));
                entry.insert("status".into(), json!(status));
                entry.insert(
                    "error".into(),
                    json!(format!(
                        "WinVerifyTrust 0x{:08x}: {}",
                        code as u32,
                        HRESULT(code).message()
                    )),
                );
                if let Some(signer) = signer {
                    entry.insert("signer".into(), json!(signer));
                }
                failed.push(Value::Object(entry));
            }
        }
        if failed.is_empty() {
            Ok(ok(json!({
                "verified": verified,
                "failed": failed,
            })))
        } else {
            Err(CliError::refused(
                "trust_verification_failed",
                format!(
                    "{} of {} file(s) did not verify with signer subject containing {subject_contains:?}",
                    failed.len(),
                    verified.len() + failed.len()
                ),
            )
            .with_extra(json!({
                "verified": verified,
                "failed": failed,
            })))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_codes_map_to_the_old_status_names() {
        assert_eq!(status_name_for_code(0x800B_0100u32 as i32), "NotSigned");
        assert_eq!(status_name_for_code(0x800B_0109u32 as i32), "NotTrusted");
        assert_eq!(status_name_for_code(0x8009_6010u32 as i32), "HashMismatch");
        assert_eq!(
            status_name_for_code(0x800B_0003u32 as i32),
            "NotSupportedFileFormat"
        );
        assert_eq!(status_name_for_code(0x8000_4005u32 as i32), "UnknownError");
    }

    #[test]
    fn subject_match_is_case_insensitive_contains() {
        assert!(subject_matches(
            "CN=Summrise Internal Code Signing, O=Summrise",
            "CN=Summrise Internal Code Signing"
        ));
        assert!(subject_matches(
            "CN=Summrise Internal Code Signing",
            "summrise internal code signing"
        ));
        assert!(!subject_matches(
            "CN=Other",
            "CN=Summrise Internal Code Signing"
        ));
    }

    #[cfg(not(windows))]
    #[test]
    fn non_windows_trust_is_unsupported() {
        let error = verify(&[PathBuf::from("/tmp/a.exe")], "CN=x").unwrap_err();
        assert_eq!(error.code, "unsupported_platform");
        assert_eq!(error.exit, 4);
    }
}
