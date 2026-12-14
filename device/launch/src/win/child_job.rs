//! The kill-on-close job that owns the supervised app child.
//!
//! Extracted from `win.rs`. The supervisor and the swap path hold an `Option<ChildJob>` and assign
//! each spawned app to it, so the struct and its two methods keep the parent's reach through
//! `pub(super)`. Its Drop closes the handle once.

use super::*;

/// The kill-on-close job that owns the supervised app child.
///
/// Despite the name, the job holds **only the app process**, never a process the app starts:
/// [`CHILD_JOB_LIMITS`] adds `SILENT_BREAKAWAY_OK`, so a `runs.exec` command and an installer run
/// through the device outlive the service stop that replaces its images. That is not a detail: the
/// installer stops this service to replace `summrise-launch.exe`, and if its own process were in
/// the job the stop would kill it before it could start the service again (measured 2026-11-06 on
/// DESKTOP-9VH92BJ). The app itself is still assigned explicitly, so closing this handle (which
/// process exit does implicitly) terminates it **when the assignment succeeded**: if
/// `AssignProcessToJobObject` fails, the supervisor logs a warning and continues, so that guarantee
/// is lost and a dead supervisor could leave the app behind. The supervisor performs a swap itself
/// and never exits while one is in flight (fix design F1), so there is no updater inside the job
/// that a stop could kill; `--apply` is an operator process started outside it. The handle lives
/// for the supervisor's whole lifetime and is deliberately not closed by hand.
pub(super) struct ChildJob(HANDLE);

impl ChildJob {
    pub(super) fn create() -> Option<ChildJob> {
        use windows_sys::Win32::System::JobObjects::{
            CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        };

        // SAFETY: CreateJobObjectW takes no pointers and its handle is checked; the zeroed limits
        // struct is plain-old-data, and the pointer/size pair handed to SetInformationJobObject is
        // exactly that struct with its matching information class; the handle is closed on the
        // failure path and, on success, owned by `ChildJob` (closed once in its Drop).
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle == 0 {
                eprintln!(
                    "launch: warning: CreateJobObject failed ({}); a killed supervisor could orphan the app",
                    io::Error::last_os_error()
                );
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = CHILD_JOB_LIMITS;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
            {
                eprintln!(
                    "launch: warning: SetInformationJobObject failed ({}); a killed supervisor could orphan the app",
                    io::Error::last_os_error()
                );
                CloseHandle(handle);
                return None;
            }
            Some(ChildJob(handle))
        }
    }

    pub(super) fn assign(&self, child: &Child) -> io::Result<()> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

        // SAFETY: both handles are live for the duration of the call - `self.0` is owned by
        // `self`, and `child.as_raw_handle()` is borrowed from `child` and not closed here - and
        // the call transfers neither ownership.
        let assigned = unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) };
        if assigned == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        // SAFETY: `self.0` is the job handle this struct owns; Drop runs once, so it is closed
        // exactly once and never used afterwards.
        unsafe { CloseHandle(self.0) };
    }
}
