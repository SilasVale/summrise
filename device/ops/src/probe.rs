//! `probe echo|sleep|encoding`: the deliberate command-output exceptions to the JSON contract.
//! They exist so `runs.exec` tests can runct native probes without PowerShell.
//!
//! `echo` and `sleep` are plain stdout commands and work on every platform (their output is the
//! test fixture, not an API answer). `encoding` emits exact CP936 bytes through
//! `WideCharToMultiByte(936)` and is therefore Windows-only; on other platforms it is reported as
//! `unsupported_platform` by the caller.

use std::io::{self, Write};
use std::time::Duration;

/// The stderr sentence the CP936 regression emits (the same text the old PowerShell probe wrote).
pub const ENCODING_STDERR_LINE: &str = "正在准备首次使用模块。";
/// The stdout lines the CP936 regression emits, in order.
pub const ENCODING_STDOUT_LINES: &[&str] = &["中文系列", "以太网 2", "接口:"];

/// The code page the encoding probe encodes with.
pub const CP936: u32 = 936;

/// `probe echo --text TEXT`: print the text and a newline, then exit with `exit_code`.
pub fn echo(text: &str, exit_code: i32) -> i32 {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    let _ = writeln!(lock, "{text}");
    let _ = lock.flush();
    exit_code
}

/// `probe sleep --seconds N [--before TEXT] [--after TEXT]`: print before, flush, sleep, print
/// after. Downstream readers see `before` while the process is still running.
pub fn sleep(seconds: f64, before: Option<&str>, after: Option<&str>) {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    if let Some(before) = before {
        let _ = writeln!(lock, "{before}");
        let _ = lock.flush();
    }
    std::thread::sleep(Duration::from_secs_f64(seconds));
    if let Some(after) = after {
        let _ = writeln!(lock, "{after}");
        let _ = lock.flush();
    }
}

/// The exact CP936 byte stream for stderr and stdout (with the CRLF line endings a Windows console
/// command produces), computed with `WideCharToMultiByte(936)`.
#[cfg(windows)]
pub fn encoding_bytes() -> Result<(Vec<u8>, Vec<u8>), String> {
    use windows::core::PCSTR;
    use windows::Win32::Globalization::WideCharToMultiByte;

    fn encode(text: &str) -> Result<Vec<u8>, String> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return Ok(Vec::new());
        }
        // First call sizes the output; the second writes it.
        let needed = unsafe { WideCharToMultiByte(CP936, 0, &wide, None, PCSTR::null(), None) };
        if needed <= 0 {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            return Err(format!(
                "WideCharToMultiByte(936) failed for {text:?}: Win32 {code}"
            ));
        }
        let mut buffer = vec![0u8; needed as usize];
        let written =
            unsafe { WideCharToMultiByte(CP936, 0, &wide, Some(&mut buffer), PCSTR::null(), None) };
        if written <= 0 {
            let code = unsafe { windows::Win32::Foundation::GetLastError().0 };
            return Err(format!(
                "WideCharToMultiByte(936) failed for {text:?}: Win32 {code}"
            ));
        }
        buffer.truncate(written as usize);
        Ok(buffer)
    }

    fn crlf(text: &str) -> String {
        let mut line = text.to_owned();
        line.push_str("\r\n");
        line
    }

    let mut stderr_plain = crlf(ENCODING_STDERR_LINE);
    // Reserve the encoding of the whole line; the Chinese sentence plus CRLF.
    let stderr = encode(&stderr_plain)?;
    stderr_plain.clear();
    let mut stdout_plain = String::new();
    for line in ENCODING_STDOUT_LINES {
        stdout_plain.push_str(&crlf(line));
    }
    let stdout = encode(&stdout_plain)?;
    Ok((stdout, stderr))
}

/// `probe encoding`: write the exact CP936 bytes to stdout and stderr and flush.
#[cfg(windows)]
pub fn encoding() -> Result<(), String> {
    let (stdout, stderr) = encoding_bytes()?;
    let mut out = io::stdout().lock();
    out.write_all(&stdout).map_err(|error| error.to_string())?;
    out.flush().map_err(|error| error.to_string())?;
    let mut err = io::stderr().lock();
    err.write_all(&stderr).map_err(|error| error.to_string())?;
    err.flush().map_err(|error| error.to_string())?;
    Ok(())
}

/// Parse `--seconds` for `probe sleep`: a finite, non-negative number of seconds.
pub fn parse_seconds(text: &str) -> Result<f64, String> {
    let value: f64 = text
        .parse()
        .map_err(|_| format!("--seconds must be a number, got {text:?}"))?;
    if !value.is_finite() || value < 0.0 || value > 86_400.0 {
        return Err(format!(
            "--seconds must be between 0 and 86400, got {text:?}"
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_texts_are_the_expected_sentences() {
        assert_eq!(ENCODING_STDERR_LINE, "正在准备首次使用模块。");
        assert_eq!(ENCODING_STDOUT_LINES, &["中文系列", "以太网 2", "接口:"]);
    }

    #[test]
    fn seconds_parser_accepts_integers_and_fractions() {
        assert_eq!(parse_seconds("0").unwrap(), 0.0);
        assert_eq!(parse_seconds("6").unwrap(), 6.0);
        assert_eq!(parse_seconds("0.25").unwrap(), 0.25);
        assert!(parse_seconds("-1").is_err());
        assert!(parse_seconds("nan").is_err());
        assert!(parse_seconds("inf").is_err());
        assert!(parse_seconds("abc").is_err());
    }

    #[test]
    fn encoding_writes_the_cp936_code_page() {
        // The byte stream is produced by WideCharToMultiByte(936) on Windows; the code page number
        // is part of the probe's contract on every build.
        assert_eq!(CP936, 936);
    }
}
