//! The glob matcher: a configured pattern split into slash-separated segments,
//! matched against a relative path with `*` and `?`.
//!
//! Split from `artifacts.rs` by cluster.

use std::path::{Component, Path};

use super::{ArtifactError, MAX_MATCHES, MAX_RELATIVE_BYTES};

// ---------- path and glob handling ----------

/// Validates a configured glob and splits it into slash-separated segments.
pub(super) fn parse_patterns(globs: &[String]) -> Result<Vec<Vec<String>>, ArtifactError> {
    if globs.len() > MAX_MATCHES {
        return Err(ArtifactError::TooMany);
    }
    let mut parsed = Vec::with_capacity(globs.len());
    for glob in globs {
        if glob.is_empty()
            || glob.len() > MAX_RELATIVE_BYTES
            || glob.chars().any(char::is_control)
            || glob.starts_with('/')
            || glob.starts_with('\\')
            || glob.as_bytes().get(1) == Some(&b':')
        {
            return Err(ArtifactError::PathEscape);
        }
        let path = Path::new(glob);
        for component in path.components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir => return Err(ArtifactError::PathEscape),
                Component::RootDir | Component::Prefix(_) => return Err(ArtifactError::PathEscape),
            }
        }
        let split: Vec<String> = glob
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(str::to_owned)
            .collect();
        if split.is_empty() {
            return Err(ArtifactError::PathEscape);
        }
        parsed.push(split);
    }
    Ok(parsed)
}

/// Matches a relative path against any configured pattern.
pub(super) fn matches_any(parts: &[String], patterns: &[Vec<String>]) -> bool {
    patterns
        .iter()
        .any(|pattern| match_segments(pattern, parts))
}

fn match_segments(pattern: &[String], path: &[String]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        // `**` matches zero or more whole segments.
        if match_segments(&pattern[1..], path) {
            return true;
        }
        return !path.is_empty() && match_segments(pattern, &path[1..]);
    }
    if path.is_empty() || !match_segment(&pattern[0], &path[0]) {
        return false;
    }
    match_segments(&pattern[1..], &path[1..])
}

fn match_segment(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    segment_match(&pattern, &name)
}

fn segment_match(pattern: &[char], name: &[char]) -> bool {
    if pattern.is_empty() {
        return name.is_empty();
    }
    match pattern[0] {
        '*' => {
            // Collapse consecutive stars so recursion stays bounded.
            let mut next = 1;
            while next < pattern.len() && pattern[next] == '*' {
                next += 1;
            }
            segment_match(&pattern[next..], name)
                || (!name.is_empty() && segment_match(pattern, &name[1..]))
        }
        '?' => !name.is_empty() && segment_match(&pattern[1..], &name[1..]),
        literal => {
            !name.is_empty() && literal == name[0] && segment_match(&pattern[1..], &name[1..])
        }
    }
}
