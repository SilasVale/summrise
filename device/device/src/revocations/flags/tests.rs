//! The rollback flag's assertions: only the literal `0` turns revocation off.

use super::*;

#[test]
fn the_rollback_flag_is_on_unless_the_operator_sets_zero() {
    assert!(enabled_from(None));
    assert!(enabled_from(Some("1")));
    assert!(!enabled_from(Some("0")), "only the literal 0 is off");
}
