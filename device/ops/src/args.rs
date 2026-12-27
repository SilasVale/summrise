//! Windows argv quoting and Windows path-identity helpers.
//!
//! The repair task's `Arguments` field is one string; the installer and the runtime both build the
//! expected value with [`join_windows_args`], so there is one definition of how a path with spaces
//! is quoted. The same quoting rules are the ones `CommandLineToArgvW` parses, which is what the
//! Task Scheduler hands to the process it starts.

/// Quote one argument with the standard Windows argv rules (`CommandLineToArgvW`).
///
/// An argument with no whitespace and no quote is returned verbatim; otherwise it is wrapped in
/// double quotes, backslashes that precede a quote are doubled, and trailing backslashes before
/// the closing quote are doubled.
pub fn quote_windows_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg
            .chars()
            .any(|c| matches!(c, ' ' | '\t' | '"' | '\n' | '\r' | '\u{0b}'));
    if !needs_quotes {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Join arguments into one Windows command-line string (a single space between tokens).
pub fn join_windows_args<I, S>(args: I) -> String
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = String::new();
    for arg in args {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&quote_windows_arg(arg.as_ref()));
    }
    out
}

/// Strip one layer of surrounding double quotes from a path string.
pub fn strip_surrounding_quotes(value: &str) -> &str {
    let trimmed = value.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// Normalize a Windows path for comparison: forward slashes to backslashes, no trailing
/// separator, lowercase.
pub fn normalize_win_path(value: &str) -> String {
    let unquoted = strip_surrounding_quotes(value);
    let mut normalized = unquoted.replace('/', "\\");
    while normalized.len() > 1 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_lowercase()
}

/// Whether `candidate` is `dir` itself or a path under `dir` (case-insensitive, separator
/// boundary). Used by `proc kill`/`proc wait` to refuse a name match that is not under the install
/// root.
pub fn path_is_under(candidate: &str, dir: &str) -> bool {
    let dir = normalize_win_path(dir);
    if dir.is_empty() {
        return false;
    }
    let candidate = normalize_win_path(candidate);
    // `candidate.starts_with(&dir)` alone would let `C:\SummriseEvil` match `C:\Summrise`.
    let dir_with_sep = format!("{dir}\\");
    candidate == dir || candidate.starts_with(&dir_with_sep)
}

/// The `x.exe` basename of a Windows path, comparing case-insensitively when asked.
pub fn basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simple_arguments_are_not_quoted() {
        assert_eq!(quote_windows_arg("repair"), "repair");
        assert_eq!(quote_windows_arg("/S"), "/S");
        assert_eq!(quote_windows_arg("--start-shell"), "--start-shell");
        assert_eq!(
            quote_windows_arg("C:\\Summrise\\summrise-ops.exe"),
            "C:\\Summrise\\summrise-ops.exe"
        );
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        assert_eq!(
            quote_windows_arg("C:\\Program Files\\Summrise"),
            "\"C:\\Program Files\\Summrise\""
        );
        assert_eq!(
            join_windows_args([
                "repair",
                "--install",
                "C:\\Program Files\\Summrise",
                "--data",
                "C:\\Program Files\\Summrise\\data",
                "--port",
                "18080",
                "--seed-sidecar",
                "C:\\Program Files\\Summrise\\summrise-device.sidecar.json",
            ]),
            "repair --install \"C:\\Program Files\\Summrise\" --data \"C:\\Program Files\\Summrise\\data\" --port 18080 --seed-sidecar \"C:\\Program Files\\Summrise\\summrise-device.sidecar.json\""
        );
    }

    #[test]
    fn empty_and_quote_and_trailing_backslash_use_the_argv_rules() {
        assert_eq!(quote_windows_arg(""), "\"\"");
        assert_eq!(quote_windows_arg("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_windows_arg("a\\"), "a\\");
        assert_eq!(
            quote_windows_arg("C:\\dir with space\\"),
            "\"C:\\dir with space\\\\\""
        );
        assert_eq!(quote_windows_arg("a\\\"b"), "\"a\\\\\\\"b\"");
    }

    #[test]
    fn path_identity_is_case_insensitive_and_boundary_checked() {
        assert!(path_is_under(
            "C:\\Program Files\\Summrise\\versions\\2.2.16\\summrise-device.exe",
            "C:\\Program Files\\Summrise"
        ));
        assert!(path_is_under(
            "c:\\program files\\summrise\\summrise-device.exe",
            "C:\\Program Files\\Summrise\\"
        ));
        assert!(!path_is_under(
            "C:\\Program Files\\SummriseEvil\\summrise-device.exe",
            "C:\\Program Files\\Summrise"
        ));
        assert!(path_is_under("C:\\Summrise", "C:\\Summrise"));
        assert!(!path_is_under("C:\\Other\\x.exe", "C:\\Summrise"));
        assert!(!path_is_under("", "C:\\Summrise"));
    }

    #[test]
    fn basename_splits_both_separators() {
        assert_eq!(
            basename("C:\\a\\b\\summrise-device.exe"),
            "summrise-device.exe"
        );
        assert_eq!(
            basename("C:/a/b/SummriseDesktop.exe"),
            "SummriseDesktop.exe"
        );
        assert_eq!(basename("explorer.exe"), "explorer.exe");
    }
}
