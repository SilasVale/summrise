//! Whether this process may dial a peer over the mesh (`SUMMRISE_P5_DIAL`).
//!
//! The flag is read here, in one place, so the rule for what enables the dial has one home:
//! exactly `1`, and nothing else.

use super::P5_DIAL_FLAG;

/// Whether one `SUMMRISE_P5_DIAL` value enables the dial: exactly `1`, and nothing else.
///
/// The pure parse is what the tests pin, without mutating the process environment.
pub fn p5_dial(value: Option<&std::ffi::OsStr>) -> bool {
    value == Some(std::ffi::OsStr::new("1"))
}

/// Whether this process may dial a peer over the mesh.
pub fn p5_dial_enabled() -> bool {
    p5_dial(std::env::var_os(P5_DIAL_FLAG).as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_p5_dial_flag_is_on_only_for_exactly_one() {
        use std::ffi::OsStr;

        assert!(p5_dial(Some(OsStr::new("1"))), "exactly `1` enables it");
        for value in ["0", "true", "yes", "", "01", "2"] {
            assert!(
                !p5_dial(Some(OsStr::new(value))),
                "{value:?} must not enable the dial"
            );
        }
        assert!(!p5_dial(None), "an unset flag is off");
    }
}
