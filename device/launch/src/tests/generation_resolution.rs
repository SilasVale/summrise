use super::*;

#[test]
fn current_wins_when_both_generations_are_consistent() {
    let tmp = TempDir::new("resolve-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");

    let choice = resolve_baseline(&install);
    match &choice {
        BaselineChoice::Current(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.3");
            assert_eq!(baseline.generation, Generation::Current);
        }
        other => panic!("expected Current, got {other:?}"),
    }
}

#[test]
fn previous_is_used_when_current_is_missing() {
    let tmp = TempDir::new("resolve-missing");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");

    let choice = resolve_baseline(&install);
    match &choice {
        BaselineChoice::Previous(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.2");
            assert_eq!(baseline.generation, Generation::Previous);
        }
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn previous_is_used_when_current_pair_disagrees() {
    let tmp = TempDir::new("resolve-inconsistent");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    // A current sidecar that describes bytes the binary does not contain.
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(
        generation_exe(&install, CURRENT_DIR),
        b"tampered current bytes",
    )
    .unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => {
            assert_eq!(baseline.sidecar.version, "2.0.2");
        }
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn a_zero_length_current_binary_falls_back_to_previous() {
    let tmp = TempDir::new("resolve-empty");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"").unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => assert_eq!(baseline.sidecar.version, "2.0.2"),
        other => panic!("expected Previous, got {other:?}"),
    }
}

#[test]
fn pending_is_never_selected_as_a_baseline() {
    let tmp = TempDir::new("resolve-pending");
    let install = install_dir(&tmp, "install");
    // `pending` is perfectly consistent, and still must not be booted: nothing probed it.
    write_generation(&install, Generation::Pending, "2.0.4", b"pending bytes");

    assert_needs_human(resolve_baseline(&install), "no baseline generation");
}

#[test]
fn pending_does_not_displace_a_consistent_current() {
    let tmp = TempDir::new("resolve-pending-current");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    write_generation(&install, Generation::Pending, "2.0.4", b"pending bytes");

    match resolve_baseline(&install) {
        BaselineChoice::Current(baseline) => assert_eq!(baseline.sidecar.version, "2.0.3"),
        other => panic!("expected Current, got {other:?}"),
    }
}

#[test]
fn neither_generation_consistent_needs_a_human_and_names_both() {
    let tmp = TempDir::new("resolve-none");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_exe(&install, CURRENT_DIR), b"corrupt").unwrap();

    let choice = resolve_baseline(&install);
    match choice {
        BaselineChoice::NeedsHuman(reason) => {
            assert!(reason.contains("current"), "reason: {reason}");
            assert!(reason.contains("previous"), "reason: {reason}");
        }
        other => panic!("expected NeedsHuman, got {other:?}"),
    }
}

#[test]
fn an_unparsable_current_sidecar_falls_back_to_previous() {
    let tmp = TempDir::new("resolve-garbage");
    let install = install_dir(&tmp, "install");
    write_generation(&install, Generation::Previous, "2.0.2", b"previous bytes");
    write_generation(&install, Generation::Current, "2.0.3", b"current bytes");
    fs::write(generation_sidecar(&install, CURRENT_DIR), b"{ not json").unwrap();

    match resolve_baseline(&install) {
        BaselineChoice::Previous(baseline) => assert_eq!(baseline.sidecar.version, "2.0.2"),
        other => panic!("expected Previous, got {other:?}"),
    }
}
