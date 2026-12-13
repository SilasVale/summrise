//! A sandboxed filesystem capability (design §4.5).
//!
//! Every path is relative to one root — `--files-root`, or `<data>/workspace` by default, which the
//! device creates at startup. The refusals are the sandbox: an absolute path, any `..` component, a
//! non-UTF-8 name, a symlink that resolves outside the root, a write whose parent is absent or
//! escapes, and a read larger than the caller's byte cap. A path is checked after canonicalization,
//! so the question is not what the string looks like but where the filesystem says it is.
//!
//! **A write does not create missing parents.** `files.mkdir` creates one directory under an
//! existing parent, so the client chooses the tree instead of the capability guessing it; a write's
//! `MissingParent` refusal names `files.mkdir` as the fix. The root itself needs no mkdir: startup
//! creates it.
//!
//! `list` returns at most [`MAX_LIST_ENTRIES`] names. A larger directory is a typed refusal rather
//! than a prefix that looks like the whole directory.
//!
//! On Windows a component must be spelled the way the filesystem stores it. An 8.3 short name
//! (`PROGRA~1`) or a name with a trailing dot is an alternate spelling of a name `list` would report
//! differently, so it is refused rather than resolved. The check compares the requested component
//! with the parent directory's entries **before the component is resolved** (the parent is
//! canonicalized only to prove it is inside the root), so the answer is the same on a volume that
//! generates 8.3 names and one that does not. A *new* name that merely
//! looks like an alias (`backup~1.txt`) is refused for the same reason: the sandbox will not guess
//! whether the OS would map it to another file.

use cap_std::fs::Dir as CapDir;
#[cfg(test)]
use std::cell::RefCell;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

mod ops;
mod path;
mod tools;
mod types;

pub use ops::{list, read, read_preview};
use ops::{mkdir, read_baseline_prefix, write};
pub use path::resolve_dir;
use path::*;
#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns};
pub use types::{Entry, FilesError, Kind, Preview};

/// The most entries [`list`] returns; a larger directory is [`FilesError::TooManyEntries`].
pub const MAX_LIST_ENTRIES: usize = 1000;

// A test-only action run after `list`'s preflight and before it opens the directory for reading.
// The hook is thread-local so concurrent tests cannot swap one another's fixtures. It exists only
// to make the pathname-replacement race deterministic; production builds do not contain it.
#[cfg(test)]
thread_local! {
    static BEFORE_LIST_ENUMERATION: RefCell<Option<Box<dyn FnOnce()>>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
fn set_before_list_enumeration(hook: impl FnOnce() + 'static) {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(hook));
    });
}

#[cfg(test)]
fn before_list_enumeration() {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}

/// List `rel` (a directory relative to `root`), sorted by name, at most [`MAX_LIST_ENTRIES`].
///
/// A directory with more entries is [`FilesError::TooManyEntries`], not a truncated list: a client
/// cannot tell a capped prefix from the whole directory, so the cap is an error it can act on.
#[cfg(test)]
mod tests;
