//! The wire shapes' own assertions: a refusal has a stable shape.

use super::*;

#[test]
fn safe_broker_errors_have_a_stable_shape() {
    let error = SafeBrokerError::new("the request was refused");
    assert_eq!(error.message, "the request was refused");
}
