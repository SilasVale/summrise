//! Path resolution for the finalize validators: non-strict canonical
//! resolution and lexical normalization. Extracted verbatim from
//! `finalize_validate.rs` as a split cut; the parent module header keeps
//! the pack/deviation register. Both helpers are `pub(super)` because the
//! config and mapping validators call them.

use std::path::{Component, Path, PathBuf};

/// `path.resolve()` non-strict (pack §5 I-2): longest existing prefix is
/// canonicalized (symlinks expanded), the remainder is normalized
/// lexically. Pure lexical normalization would falsely pass a missing path
/// beneath a symlinked parent.
pub(super) fn nonstrict_resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let components: Vec<Component<'_>> = absolute.components().collect();
    // Longest existing prefix (by symlink_metadata presence).
    let mut prefix_len = 1; // at least the root
    let mut candidate = PathBuf::from("/");
    for component in &components {
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                // `..` stops the existing-prefix scan lexically below; the
                // remainder pass applies it. Break to keep prefix canonical.
                break;
            }
            Component::Normal(part) => {
                let next = candidate.join(part);
                if next.symlink_metadata().is_ok() {
                    candidate = next;
                    prefix_len += 1;
                } else {
                    break;
                }
            }
            Component::Prefix(_) => {}
        }
    }
    let mut resolved = candidate
        .canonicalize()
        .unwrap_or_else(|_| lexical_normalize(&candidate));
    for component in &components[prefix_len.min(components.len())..] {
        match component {
            Component::Normal(part) => resolved.push(part),
            Component::ParentDir => {
                resolved.pop();
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    resolved
}

/// Lexical `PurePosixPath` normalization: `.` and duplicate separators
/// removed, `..` kept. `Path::components` already performs most of this for
/// absolute paths; rebuilding from components pins the form down.
pub(super) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => out.push(".."),
            Component::Normal(part) => out.push(part),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}
