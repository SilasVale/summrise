use super::*;

/// The grammar: a set id is the random legacy base plus the relay it names.
#[test]
fn a_suffixed_relay_session_id_round_trips_through_the_grammar() {
    let relay: SocketAddr = "10.0.0.7:9000".parse().expect("an address");
    let id = relay_session_id(relay);
    let (base, parsed) = split_relay_session(&id);
    assert_eq!(base.len(), 32, "the base stays the legacy 32 hex: {id}");
    assert!(base.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(parsed, Some(relay));

    let legacy = "0123456789abcdef0123456789abcdef";
    assert_eq!(split_relay_session(legacy), (legacy, None));
}

/// The rollback flag: on by default, off only for the exact value `0`.
#[test]
fn the_relay_set_flag_is_on_unless_the_operator_sets_zero() {
    assert!(relay_set_enabled_from(None));
    assert!(relay_set_enabled_from(Some("1")));
    assert!(!relay_set_enabled_from(Some("0")));
}

/// A suffix outside the target's configured set is a refusal; a suffix
/// inside it is that relay; no suffix is the primary.
#[test]
fn a_target_refuses_a_relay_it_does_not_configure() {
    let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
    let outside: SocketAddr = "127.0.0.1:9002".parse().expect("an address");
    let base = "0123456789abcdef0123456789abcdef";

    assert_eq!(
        target_relay(&[primary, second], &format!("{base}@{second}")),
        Some(second)
    );
    assert_eq!(
        target_relay(&[primary, second], &format!("{base}@{outside}")),
        None,
        "a target must never dial a relay it does not configure"
    );
}

#[test]
fn a_session_id_without_a_suffix_uses_the_primary() {
    let primary: SocketAddr = "127.0.0.1:9000".parse().expect("an address");
    let second: SocketAddr = "127.0.0.1:9001".parse().expect("an address");
    let legacy = "0123456789abcdef0123456789abcdef";
    assert_eq!(target_relay(&[primary, second], legacy), Some(primary));
    assert_eq!(target_relay(&[], legacy), None);
}
