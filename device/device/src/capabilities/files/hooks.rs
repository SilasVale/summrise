//! The test-only instrumentation of `list`: an action run after its preflight and before it
//! opens the directory for reading.
//!
//! Extracted from `files.rs`. The hook is thread-local so concurrent tests cannot swap one
//! another's fixtures; it exists only to make the pathname-replacement race deterministic,
//! and production builds do not contain it.

use std::cell::RefCell;

// A test-only action run after `list`'s preflight and before it opens the directory for reading.
// The hook is thread-local so concurrent tests cannot swap one another's fixtures. It exists only
// to make the pathname-replacement race deterministic; production builds do not contain it.
#[cfg(test)]
thread_local! {
    static BEFORE_LIST_ENUMERATION: RefCell<Option<Box<dyn FnOnce()>>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn set_before_list_enumeration(hook: impl FnOnce() + 'static) {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(hook));
    });
}

#[cfg(test)]
pub(super) fn before_list_enumeration() {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}
