//! The one wildcard rule: `*` matches any run of characters, every other byte
//! is literal.
//!
//! Split from `auth.rs` by cluster.

/// Whether `pattern` matches `name`, with `*` as the only special byte.
///
/// A linear backtracking matcher: it allocates nothing and cannot blow up on a pathological pattern
/// the way a recursive one can. `*` matches any run of bytes, including the empty one, so
/// `terminal.*` covers both `terminal.create` and `terminal.`.
pub fn pattern_matches(pattern: &str, name: &str) -> bool {
    let pattern = pattern.as_bytes();
    let name = name.as_bytes();
    let mut p = 0;
    let mut n = 0;
    let mut star = None;
    let mut resumed = 0;

    while n < name.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            resumed = n;
            p += 1;
        } else if p < pattern.len() && pattern[p] == name[n] {
            p += 1;
            n += 1;
        } else if let Some(star_at) = star {
            p = star_at + 1;
            resumed += 1;
            n = resumed;
        } else {
            return false;
        }
    }

    pattern[p..].iter().all(|byte| *byte == b'*')
}
