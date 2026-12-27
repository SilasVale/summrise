//! Case-insensitive glob matching for process image names (`*` and `?`, everything else literal)
//! and case-insensitive substring matching for command lines.

/// Match `text` against `pattern` where `*` matches any run of characters (including none) and `?`
/// matches one character. With `case_insensitive`, both sides are compared in lowercase.
///
/// A pattern with no wildcard is an exact match, which is what `proc kill --name summrise-device.exe`
/// relies on. The matcher is a dynamic program over the two character sequences; patterns and
/// process names are short.
pub fn glob_match(pattern: &str, text: &str, case_insensitive: bool) -> bool {
    let pattern: Vec<char> = if case_insensitive {
        pattern.to_lowercase().chars().collect()
    } else {
        pattern.chars().collect()
    };
    let text: Vec<char> = if case_insensitive {
        text.to_lowercase().chars().collect()
    } else {
        text.chars().collect()
    };
    let (m, n) = (pattern.len(), text.len());
    // `dp[j]` = pattern prefix of the current row matches text[..j].
    let mut previous = vec![false; n + 1];
    previous[0] = true;
    for i in 1..=m {
        let mut current = vec![false; n + 1];
        let p = pattern[i - 1];
        if p == '*' {
            current[0] = previous[0];
            for j in 1..=n {
                current[j] = previous[j] || current[j - 1];
            }
        } else {
            for j in 1..=n {
                current[j] = previous[j - 1] && (p == '?' || p == text[j - 1]);
            }
        }
        previous = current;
    }
    previous[n]
}

/// Case-insensitive substring test (used for `--cmdline`).
pub fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_name_matches_case_insensitively() {
        assert!(glob_match(
            "summrise-device.exe",
            "Summrise-Device.EXE",
            true
        ));
        assert!(!glob_match(
            "summrise-launch.exe",
            "summrise-device.exe",
            true
        ));
        assert!(!glob_match(
            "summrise-device.exe",
            "summrise-device.exe.bak",
            true
        ));
        assert!(!glob_match("summrise-device", "summrise-device.exe", true));
    }

    #[test]
    fn star_and_question_mark() {
        assert!(glob_match("chrome*", "chrome-headless-shell.exe", true));
        assert!(glob_match("chrome*", "chrome.exe", true));
        assert!(!glob_match("chrome*", "msedge.exe", true));
        assert!(glob_match("summrise-????.exe", "summrise-ops1.exe", true));
        assert!(!glob_match("summrise-???.exe", "summrise-ops1.exe", true));
        assert!(glob_match("*device*", "summrise-device.exe", true));
        assert!(glob_match("*", "anything", true));
        assert!(glob_match("", "", true));
        assert!(!glob_match("", "x", true));
    }

    #[test]
    fn colon_and_brackets_are_literal() {
        assert!(glob_match("a[b]c", "a[b]c", true));
        assert!(!glob_match("a[b]c", "ab", true));
        assert!(glob_match("a?c", "a-c", true));
    }

    #[test]
    fn cmdline_substring_is_case_insensitive() {
        assert!(contains_ignore_case(
            "--user-data-dir=C:\\Data\\Chrome-Profile\\default",
            "chrome-profile"
        ));
        assert!(!contains_ignore_case("--headless", "chrome-profile"));
    }
}
