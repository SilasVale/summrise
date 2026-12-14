//! The interactive desktop: its names, the input-desktop guard, and a screen capture.
//!
//! Split out of the crate root as a pure move; `lib.rs` re-exports the public items so
//! `summrise_winsys::*` paths keep working.

use std::io;
use std::mem::{size_of, zeroed};

use windows_sys::Win32::Foundation::{FALSE, HANDLE};

/// One frame of the interactive desktop, top-down RGBA.
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The name of the desktop the user is looking at: `Default` when the session is unlocked, `Winlogon`
/// (or `Screen-saver`) when it is locked.
///
/// A capture of a locked session is not a picture of anything, and Windows will happily return a black
/// frame for one; the caller is expected to refuse instead.
pub fn input_desktop_name() -> io::Result<String> {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
    };

    // SAFETY: the handle is closed on every path below; the name buffer is sized by the call itself.
    unsafe {
        let desktop = OpenInputDesktop(0, FALSE, 0x0001 /* DESKTOP_READOBJECTS */);
        if desktop == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut needed = 0u32;
        let _ = GetUserObjectInformationW(desktop, UOI_NAME, std::ptr::null_mut(), 0, &mut needed);
        let mut buffer = vec![0u16; (needed as usize / 2).max(1)];
        let read = GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            buffer.as_mut_ptr() as *mut _,
            (buffer.len() * 2) as u32,
            &mut needed,
        );
        let error = io::Error::last_os_error();
        CloseDesktop(desktop);
        if read == 0 {
            return Err(error);
        }
        let end = buffer
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(buffer.len());
        Ok(String::from_utf16_lossy(&buffer[..end]))
    }
}

/// The window station this process was started on (`WinSta0` is the interactive one).
pub fn process_window_station_name() -> io::Result<String> {
    use windows_sys::Win32::System::StationsAndDesktops::GetProcessWindowStation;

    // SAFETY: the handle is process-owned and must not be closed; the buffer is sized by the call.
    unsafe {
        let station = GetProcessWindowStation();
        if station == 0 {
            return Err(io::Error::last_os_error());
        }
        user_object_name(station)
    }
}

/// The desktop this thread is attached to (`Default` is the one the user sees).
pub fn current_thread_desktop_name() -> io::Result<String> {
    use windows_sys::Win32::System::StationsAndDesktops::GetThreadDesktop;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;

    // SAFETY: the handle is owned by the thread; the buffer is sized by the call.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId());
        if desktop == 0 {
            return Err(io::Error::last_os_error());
        }
        user_object_name(desktop)
    }
}

unsafe fn user_object_name(handle: HANDLE) -> io::Result<String> {
    use windows_sys::Win32::System::StationsAndDesktops::{GetUserObjectInformationW, UOI_NAME};
    let mut needed = 0u32;
    let _ = GetUserObjectInformationW(handle, UOI_NAME, std::ptr::null_mut(), 0, &mut needed);
    let mut buffer = vec![0u16; (needed as usize / 2).max(1)];
    let read = GetUserObjectInformationW(
        handle,
        UOI_NAME,
        buffer.as_mut_ptr() as *mut _,
        (buffer.len() * 2) as u32,
        &mut needed,
    );
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..end]))
}

/// Attach the calling thread to the input desktop, for the length of one capture.
///
/// A shell started by a service/task can inherit a process window station whose threads are not on
/// the desktop the user is looking at. `OpenInputDesktop` finds the right one; `SetThreadDesktop`
/// moves this thread (the HTTP handler has no windows or hooks, which is the only case the call
/// allows). The handle stays open until the guard drops, then is closed; the thread keeps its
/// reference for the rest of the request.
pub struct InputDesktop(HANDLE);

impl Drop for InputDesktop {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenInputDesktop and is closed exactly once.
        unsafe {
            windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(self.0);
        }
    }
}

pub fn attach_input_desktop() -> io::Result<InputDesktop> {
    use windows_sys::Win32::System::StationsAndDesktops::{
        OpenInputDesktop, SetThreadDesktop, DESKTOP_READOBJECTS, DESKTOP_SWITCHDESKTOP,
    };

    // SAFETY: the desktop handle is closed on the failure path and owned by the guard on success.
    unsafe {
        let desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS | DESKTOP_SWITCHDESKTOP);
        if desktop == 0 {
            return Err(io::Error::last_os_error());
        }
        if SetThreadDesktop(desktop) == 0 {
            let error = io::Error::last_os_error();
            windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(desktop);
            return Err(error);
        }
        Ok(InputDesktop(desktop))
    }
}

/// Capture the primary screen as top-down RGBA.
///
/// The sequence is the shortest GDI one that produces pixels: a screen DC, a memory DC with a
/// compatible bitmap, one `BitBlt`, and one `GetDIBits` into a 32-bit top-down buffer. Every handle is
/// released on every path, including the failure paths, which is why the calls are sequenced rather
/// than nested.
pub fn capture_primary_screen() -> io::Result<Screen> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    // SAFETY: every handle created here is released before the function returns, and the buffers are
    // sized by the values Windows reports.
    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return Err(io::Error::other("the desktop reports no size"));
        }
        let screen = GetDC(0);
        if screen == 0 {
            return Err(io::Error::other(format!(
                "GetDC(0): {}",
                io::Error::last_os_error()
            )));
        }
        let memory = CreateCompatibleDC(screen);
        if memory == 0 {
            let error = io::Error::last_os_error();
            ReleaseDC(0, screen);
            return Err(io::Error::other(format!("CreateCompatibleDC: {error}")));
        }
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        if bitmap == 0 {
            let error = io::Error::last_os_error();
            DeleteDC(memory);
            ReleaseDC(0, screen);
            return Err(io::Error::other(format!("CreateCompatibleBitmap: {error}")));
        }
        let previous = SelectObject(memory, bitmap);
        let copied = BitBlt(memory, 0, 0, width, height, screen, 0, 0, SRCCOPY);
        // GetDIBits fails with ERROR_INVALID_HANDLE when the bitmap is still selected into the
        // memory DC. RDP's display driver enforces what a local GPU driver often tolerates, which
        // is why this worked on some machines and answered "no surface" on 14RJCR8.
        SelectObject(memory, previous);

        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = if copied != 0 {
            GetDIBits(
                memory,
                bitmap,
                0,
                height as u32,
                rgba.as_mut_ptr() as *mut _,
                &mut info,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };
        let error = io::Error::last_os_error();

        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(0, screen);

        if copied == 0 {
            return Err(io::Error::other(format!("BitBlt: {error}")));
        }
        if lines == 0 {
            return Err(io::Error::other(format!("GetDIBits: {error}")));
        }
        // GDI hands back BGRA; the PNG the caller writes wants RGBA.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Ok(Screen {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}
