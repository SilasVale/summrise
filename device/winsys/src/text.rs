//! Decoding a child process's redirected output on Windows.
//!
//! A console application writes redirected stdout/stderr in the console code page, not in UTF-8:
//! on a Chinese Windows `powershell.exe` writes CP936 bytes for a Chinese path or message. Decoding
//! those bytes as UTF-8 produces U+FFFD replacement characters, which is the mojibake a person sees
//! in the Run window and an AI client sees in `runs.exec`.
//!
//! The active code page is the attached console's output code page when there is one (an
//! interactive run or a test), the system ANSI code page otherwise (the shipped service has no
//! console and PowerShell/.NET falls back to it), with the OEM code page as the last resort.

use std::ptr;

use windows_sys::Win32::Foundation::FALSE;
use windows_sys::Win32::Globalization::{
    GetACP, GetOEMCP, IsDBCSLeadByteEx, MultiByteToWideChar, MB_ERR_INVALID_CHARS,
};
use windows_sys::Win32::System::Console::GetConsoleOutputCP;

/// The UTF-8 Windows code page number.
const CP_UTF8: u32 = 65001;

/// The code page a child's redirected output is written in.
///
/// `GetConsoleOutputCP` answers 0 when the process has no console; PowerShell/.NET then uses the
/// system ANSI code page, which is what a service-hosted run sees.
pub fn console_output_code_page() -> u32 {
    // SAFETY: no arguments and no pointer; the call only reads the process console state.
    let console = unsafe { GetConsoleOutputCP() };
    if console != 0 {
        return console;
    }
    // SAFETY: no arguments and no pointer; the ANSI code page is process-wide state.
    let ansi = unsafe { GetACP() };
    if ansi != 0 {
        return ansi;
    }
    // SAFETY: no arguments and no pointer; the OEM code page is process-wide state.
    unsafe { GetOEMCP() }
}

/// Decode captured console bytes with the active code page, falling back to the OEM code page.
///
/// `None` means no installed code page could decode the bytes; the caller renders them lossily
/// rather than inventing text. UTF-8 is decoded strictly, so a code page that is itself UTF-8
/// never turns invalid input into replacement characters claimed as text.
pub fn decode_console_output(bytes: &[u8]) -> Option<String> {
    let page = console_output_code_page();
    if let Some(text) = decode_code_page(bytes, page) {
        return Some(text);
    }
    // SAFETY: no arguments and no pointer; the OEM code page is process-wide state.
    let oem = unsafe { GetOEMCP() };
    if oem != 0 && oem != page {
        return decode_code_page(bytes, oem);
    }
    None
}

/// Decode `bytes` with one Windows code page.
///
/// UTF-8 (`65001`) is strict and answers `None` for invalid input. Legacy pages use the OS
/// decoder, which substitutes the code page's own replacement for an invalid byte and therefore
/// always answers text (unless the API itself refuses the buffer).
pub fn decode_code_page(bytes: &[u8], code_page: u32) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if bytes.len() > i32::MAX as usize || code_page == 0 {
        return None;
    }
    let flags = if code_page == CP_UTF8 {
        MB_ERR_INVALID_CHARS
    } else {
        0
    };
    let len = bytes.len() as i32;
    // SAFETY: `bytes` is a valid slice of `len` bytes; a null output buffer asks only for the
    // required UTF-16 length and no output memory is written.
    let needed =
        unsafe { MultiByteToWideChar(code_page, flags, bytes.as_ptr(), len, ptr::null_mut(), 0) };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `wide` holds exactly `needed` elements and `bytes` is valid for `len` reads; the
    // API writes at most `needed` UTF-16 code units into `wide`.
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            flags,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

/// How many trailing bytes of `bytes` may be the first half of a two-byte character the active
/// code page did not complete yet (0 or 1).
///
/// Only a double-byte code page (936, 950, 932, 949, …) can split a character across two reads;
/// the lead byte is held by the caller until the next read or the end of the stream.
pub fn incomplete_tail(bytes: &[u8]) -> usize {
    let Some(&last) = bytes.last() else {
        return 0;
    };
    let page = console_output_code_page();
    // SAFETY: no pointers; `IsDBCSLeadByteEx` reads the installed code page table for one byte.
    if unsafe { IsDBCSLeadByteEx(page, last) } != FALSE {
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_passes_through_every_code_page() {
        assert_eq!(decode_code_page(b"hello", 936).as_deref(), Some("hello"));
        assert_eq!(decode_code_page(b"", 936).as_deref(), Some(""));
    }

    #[test]
    fn a_legacy_page_decodes_bytes_utf8_would_reject() {
        // Windows-1252 0x80 is the euro sign; it is not valid UTF-8 on its own.
        assert_eq!(decode_code_page(&[0x80], 1252).as_deref(), Some("\u{20ac}"));
    }

    #[test]
    fn utf8_is_strict_on_this_seam() {
        assert_eq!(
            decode_code_page("中文".as_bytes(), CP_UTF8).as_deref(),
            Some("中文")
        );
        assert_eq!(decode_code_page(&[0xCF, 0xB5, 0xC1, 0xD0], CP_UTF8), None);
    }

    #[test]
    fn the_active_page_can_decode_a_gbk_chinese_word_as_chinese() {
        // CP936 is installed on Chinese and most Windows systems; where it is absent the call is
        // allowed to answer None and the caller falls back to lossy rendering.
        if let Some(text) = decode_code_page(&[0xCF, 0xB5, 0xC1, 0xD0], 936) {
            assert_eq!(text, "系列");
        }
    }

    #[test]
    fn a_double_byte_lead_at_the_end_is_reported_as_incomplete() {
        // The test runs under the active code page; only a double-byte page can have lead bytes.
        let page = console_output_code_page();
        // SAFETY: no pointers; a hint for the test's own input selection.
        let is_dbcs = unsafe { IsDBCSLeadByteEx(page, 0xD6) != FALSE };
        if is_dbcs {
            assert_eq!(incomplete_tail(&[0xD6]), 1);
            assert_eq!(incomplete_tail(&[0xD6, 0xD0]), 0);
        } else {
            assert_eq!(incomplete_tail(&[0xD6]), 0);
        }
    }
}
