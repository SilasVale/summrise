//! The node id's canonical shape.

use super::*;

#[test]
fn the_node_id_is_exactly_sixty_four_lowercase_hex() {
    let valid = "0123456789abcdef".repeat(4);
    assert_eq!(
        NodeId::parse(&valid)
            .expect("64 lowercase hex is a node id")
            .as_str(),
        valid
    );

    // One refusal per bad shape.
    let uppercase = "0123456789ABCDEF".repeat(4);
    let short = "0".repeat(63);
    let long = "0".repeat(65);
    let non_hex = format!("{}g", "0".repeat(63));
    for bad in [&uppercase, &short, &long, &non_hex] {
        assert!(NodeId::parse(bad).is_err(), "{bad} is not a node id");
    }

    assert_eq!(
        NodeId::parse(&uppercase).expect_err("uppercase is refused"),
        NodeIdError::NotLowercaseHex { index: 10, ch: 'A' }
    );
    assert_eq!(
        NodeId::parse(&short).expect_err("short is refused"),
        NodeIdError::Length { len: 63 }
    );
    assert_eq!(
        NodeId::parse(&long).expect_err("long is refused"),
        NodeIdError::Length { len: 65 }
    );
    assert_eq!(
        NodeId::parse(&non_hex).expect_err("non-hex is refused"),
        NodeIdError::NotLowercaseHex { index: 63, ch: 'g' }
    );
}
