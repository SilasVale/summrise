//! The flag decision, as one pure function.

use super::*;

#[test]
fn the_browser_entry_flag_is_off_unless_it_is_exactly_one() {
    assert!(p5_entry_from(Some("1")));
    for off in [None, Some("0"), Some("true"), Some("on"), Some("")] {
        assert!(!p5_entry_from(off), "{off:?} is not 1");
    }
}
