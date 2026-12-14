//! The flag decision, as one pure function.

use super::*;

#[test]
fn the_browser_entry_flag_is_on_unless_explicitly_disabled() {
    assert!(
        p5_entry_from(None),
        "unset is the default deployment: mounted"
    );
    assert!(p5_entry_from(Some("1")));
    assert!(p5_entry_from(Some("true")));
    assert!(p5_entry_from(Some("")));
    assert!(!p5_entry_from(Some("0")), "the explicit kill switch");
}
