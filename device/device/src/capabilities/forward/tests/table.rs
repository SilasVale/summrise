//! The rule table's own tests: one address per rule, persistence across a
//! registry, the cap, refused writes, the owner-only credential file, a damaged
//! document, and the pin.

use super::*;

/// Two rules cannot own one address: the second would bind nothing while the table showed it as
/// configured, which is the state an operator then debugs in the wrong place.
///
/// MUTATION: drop the `AddressTaken` arm -> this adds the second rule and the assertion fails.
#[tokio::test]
async fn two_rules_cannot_own_one_address() {
    let fixture = Fixture::new("address");
    fixture
        .registry
        .add(&spec("a", "100.64.0.5:9001", "10.0.0.1:80", "u@h:22"))
        .expect("the first rule");
    let error = fixture
        .registry
        .add(&spec("b", "100.64.0.5:9001", "10.0.0.2:80", "u@h:22"))
        .expect_err("the same address twice");
    match error {
        ForwardError::AddressTaken { listen, incumbent } => {
            assert_eq!(listen, "100.64.0.5:9001");
            assert_eq!(incumbent, "a");
        }
        other => panic!("expected AddressTaken, got {other}"),
    }
    // The refused add changed nothing: one rule, and it is the first one.
    assert_eq!(fixture.registry.rules().len(), 1);
}

/// The file is the commit point: a rule survives a NEW registry over the same directory, which is
/// what makes it outlive a restart.
///
/// MUTATION: drop the `save` call in `add` -> the reloaded registry is empty and this fails.
#[test]
fn a_rule_outlives_the_registry_that_wrote_it() {
    let fixture = Fixture::new("persist");
    let rule = fixture
        .registry
        .add(&spec(
            "kept",
            "100.64.0.5:9101",
            "10.0.0.1:443",
            "zss@100.64.0.9:22",
        ))
        .expect("the rule");
    let reloaded = ForwardRegistry::new(&fixture.dir);
    assert_eq!(reloaded.rules(), vec![rule]);
}

/// **THE CAP IS REAL, AND REPLACING A RULE AT THE CAP STILL WORKS.** `RULES_MAX` exists because
/// every rule is a listening socket and an SSH hop, so the fifth rule is refused — but an EDIT of
/// an existing name is not a fifth rule, and refusing it would make a full device unmaintainable
/// (the only way to change anything would be to delete something first).
///
/// MUTATION (run, not asserted): with `!replacing &&` dropped from the cap check, this went
/// `FAILED. 0 passed; 1 failed` with `the fourth rule can still be edited: TooManyRules { max: 4 }`.
/// Restored, it is green.
#[tokio::test]
async fn the_fifth_rule_is_refused_and_an_edit_at_the_cap_is_not() {
    let fixture = Fixture::new("cap");
    for index in 0..RULES_MAX {
        fixture
            .registry
            .add(&spec(
                &format!("r{index}"),
                &format!("127.0.0.1:{}", 19000 + index as u16),
                "10.0.0.1:80",
                "u@h:22",
            ))
            .expect("a rule below the cap");
    }
    assert_eq!(fixture.registry.rules().len(), RULES_MAX);

    let fifth = fixture
        .registry
        .add(&spec("r5", "127.0.0.1:19500", "10.0.0.1:80", "u@h:22"))
        .expect_err("the fifth rule is refused");
    match fifth {
        ForwardError::TooManyRules { max } => assert_eq!(max, RULES_MAX),
        other => panic!("expected TooManyRules, got {other}"),
    }
    // THE REFUSAL CHANGED NOTHING: still four, and none of them is `r5`.
    assert_eq!(fixture.registry.rules().len(), RULES_MAX);
    assert!(!fixture
        .registry
        .rules()
        .iter()
        .any(|rule| rule.name == "r5"));

    // …and the fourth rule CAN still be edited, which is what keeps a full device usable.
    fixture
        .registry
        .add(&spec("r3", "127.0.0.1:19501", "10.0.0.9:443", "u@h:22"))
        .expect("the fourth rule can still be edited");
    assert_eq!(fixture.registry.rules().len(), RULES_MAX);
    let edited = fixture
        .registry
        .rules()
        .into_iter()
        .find(|rule| rule.name == "r3")
        .expect("r3 is still configured");
    assert_eq!(edited.listen, "127.0.0.1:19501");
}

/// **A WRITE THAT FAILS LEAVES THE REGISTRY AS IT WAS.** The file is the commit point: if
/// `forwards.json` cannot be written, the in-memory table must not grow a rule that nothing will
/// restore after a restart — a rule that lives only until the next boot is worse than a refusal,
/// because the operator saw it succeed.
///
/// The failure is made REAL, not simulated: the table's own directory is made read-only, so
/// `save` fails the way it would on a full disk or a refused permission.
///
/// MUTATION (run, not asserted): with the in-memory insert moved above `save(...)?`, this went
/// `FAILED. 0 passed; 1 failed` with `the in-memory table did not grow: [Rule { name: "never", … }]`
/// — the rule the operator saw refused, present in the table. Restored, it is green.
/// **UNIX-ONLY, AND THE WINDOWS CROSS-CHECK IS WHAT SAID SO.** A read-only DIRECTORY is the only
/// portable-enough way to make `save` fail for real, and "read-only" is a mode on Unix and an
/// attribute on Windows. The repository's convention for a mode assertion is `#[cfg(unix)]`
/// (`enroll.rs`'s token test); this test had none until `cargo check --target
/// x86_64-pc-windows-gnu --all-targets` refused it — the Windows CI job runs
/// `cargo test -p summrise-device`, so it would have been a red job, not a missing test.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_write_does_not_change_the_table() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new("readonly");
    let path = fixture.dir.join(FORWARDS_FILE);
    let read_only = fixture.dir.clone();
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o500))
        .expect("the directory becomes read-only");

    let refused = fixture
        .registry
        .add(&spec("never", "127.0.0.1:19600", "10.0.0.1:80", "u@h:22"))
        .map_err(|error| error.to_string());
    // Restore the mode before asserting, so a panic does not leave an undeletable directory.
    std::fs::set_permissions(&read_only, std::fs::Permissions::from_mode(0o700))
        .expect("the directory is writable again");

    let refused = refused.expect_err("a table that cannot be written must refuse the rule");
    assert!(
        !refused.is_empty(),
        "the refusal carries its reason: {refused}"
    );
    assert!(
        fixture.registry.rules().is_empty(),
        "the in-memory table did not grow: {:?}",
        fixture.registry.rules()
    );
    assert!(!path.exists(), "no half-written file was left behind");
}

/// **THE PIN SURVIVES A RESTART, BECAUSE IT IS IN THE ROW.** A rule is loaded from
/// `forwards.json` at boot with nobody present; a pin that lived only in the call that created it
/// would be gone by the time the executor connects.
#[test]
fn a_pin_outlives_the_registry_that_wrote_it() {
    let fixture = Fixture::new("pin-persist");
    let pin = Some("SHA256:abc123def456".to_owned());
    let first = &fixture.registry;
    let mut spec = RuleSpec::parse(
        "pinned",
        "127.0.0.1:1",
        "127.0.0.1:2",
        "u@h:22",
        password(),
        pin.as_deref(),
    )
    .expect("a valid rule");
    spec.host_key = pin.clone();
    first.add(&spec).expect("the rule");

    let second = ForwardRegistry::new(&fixture.dir);
    let recovered = second
        .rules()
        .into_iter()
        .find(|rule| rule.name == "pinned")
        .expect("the rule came back");
    assert_eq!(recovered.host_key, pin, "the fingerprint is in the row");
}

/// **THE CREDENTIAL IS ON DISK WITHOUT BEING A WORSE SECRET THAN THE REST OF THE DEVICE.**
/// `forwards.json` holds an `Auth` — a password, or the path of a private key — and it is written
/// by `save`, which creates a sibling through `fsutil::create_new_sibling` (an owner-only mode on
/// Unix). This test reads the MODE the file actually lands with, because a rule that is secure in
/// the doc comment and `0o644` on disk is not secure.
///
/// It is Unix-only and skipped elsewhere, which is the repository's convention for a mode
/// assertion (`enroll.rs`'s token test does the same) — the mode is the fact, and Windows has no
/// number for it.
///
/// MUTATION (run, not asserted), and it found the defect before the fix did: with the sibling
/// created by the plain `create_new_sibling`, this went `FAILED` on the FIRST run with
/// `…/forwards.json holds a credential and is owner-only, not 644` — the table the module had
/// been writing since it was added. `create_new_sibling_private` sets 0600 at `open`; restored,
/// green.
#[cfg(unix)]
#[tokio::test]
async fn the_table_with_its_credential_is_owner_only() {
    use std::os::unix::fs::PermissionsExt as _;

    let fixture = Fixture::new("mode");
    fixture
        .registry
        .add(&spec("secret", "127.0.0.1:19700", "10.0.0.1:80", "u@h:22"))
        .expect("the rule is configured");
    let path = fixture.dir.join(FORWARDS_FILE);
    let mode = std::fs::metadata(&path)
        .expect("the table is a file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode,
        0o600,
        "{} holds a credential and is owner-only, not {mode:o}",
        path.display()
    );
    // And the credential really is IN it — the mode matters because the content is this.
    let text = std::fs::read_to_string(&path).expect("the table is readable");
    let table: serde_json::Value = serde_json::from_str(&text).expect("the table is JSON");
    assert_eq!(
        table["rules"][0]["auth"]["password"], "unused-by-these-tests",
        "the password is stored in the row: {text}"
    );
}

/// **A MALFORMED TABLE IS AN EMPTY TABLE, NOT A DEVICE THAT WILL NOT START.** `load` runs at
/// construction, before the server is up; returning an error there would make one bad byte in a
/// configuration file stop the whole product. This asserts the tolerance AND its cost: the rule
/// the operator wrote is gone, and nothing says so beyond the empty table.
///
/// **AND IT IS NO LONGER SILENT.** The empty table is the behaviour a device-start needs; saying
/// nothing is not, because every rule in the file is gone and the only symptom is a listening
/// port that is not there. `load` now prints the path and the parse error to stderr, the same way
/// this module reports a log line it could not write.
///
/// MUTATION (run, not asserted): with `load`'s `unwrap_or_default` restored, this test still
/// passes — **and that is the point of writing it down**: the tolerance is old behaviour and no
/// test could see the difference until someone read the function. The assertion below is on the
/// table, and the sentence that now accompanies it is a stderr line a unit test cannot capture.
#[test]
fn a_damaged_table_loads_as_empty_rather_than_refusing_to_start() {
    let fixture = Fixture::new("damaged");
    let path = fixture.dir.join(FORWARDS_FILE);
    std::fs::write(&path, "{ this is not json").expect("the file is written");

    let rebuilt = std::sync::Arc::new(ForwardRegistry::new(&fixture.dir));
    assert!(
        rebuilt.rules().is_empty(),
        "a damaged table is empty, not a panic: {:?}",
        rebuilt.rules()
    );
    // …and the next save replaces it, so the damage is not permanent.
    rebuilt
        .add(&spec("fresh", "127.0.0.1:19701", "10.0.0.1:80", "u@h:22"))
        .expect("a rule can still be added");
    assert_eq!(rebuilt.rules().len(), 1);
    let text = std::fs::read_to_string(&path).expect("the table is readable");
    assert!(
        text.contains("fresh"),
        "the damaged file was replaced: {text}"
    );
}

/// **THE CREDENTIAL IS WRITTEN TO THE TABLE AND NOWHERE ELSE.**
/// `forwards.json` holds a rule's password or its key path, and D5 says it is protected by
/// whatever protects `<data>`. **That promise is only true if nothing else in this module writes
/// the credential out.** The two ways it leaks are a log line built from the whole row and an
/// error that formats the `Auth` — and `Auth` already has a custom `Debug` that redacts, which is
/// a promise no test in this module was checking.
///
/// The sweep is over the fixture's whole directory (the table and `events.jsonl`), and the
/// password is distinctive so a hit cannot be a coincidence.
///
/// MUTATION (run, not asserted): adding `"auth": rule.auth` to `audit_refusal`'s event made this
/// fail with `the password is in exactly the table, not in ["forwards.json", "events.jsonl"]`.
/// Restored, green. (The mutation is what a careless "log the whole row" would produce, and the
/// `Auth` type's own redacting `Debug` does not help a `serde_json::json!` call that names the
/// field directly.)
#[tokio::test]
async fn the_credential_is_in_the_table_and_in_no_other_file() {
    use tokio::io::AsyncReadExt as _;

    let password = "SWEEP-ME-hunter2-DO-NOT-LEAK";
    let fixture = Fixture::new("leak");
    let port = free_port();
    // A `via` nothing answers on, so the rule is refused and an event line IS written — the
    // leak this test looks for would ride on exactly that line.
    let spec = RuleSpec::parse(
        "leaky",
        &format!("127.0.0.1:{port}"),
        "127.0.0.1:9",
        "u@127.0.0.1:1",
        Auth::Password {
            password: password.to_owned(),
        },
        None,
    )
    .expect("the rule");
    fixture.registry.add(&spec).expect("the rule is configured");
    assert!(
        wait_listening(&fixture.registry, "leaky", true).await,
        "the listener is up"
    );
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("a connection to the rule");
    let mut sink = [0u8; 8];
    let _ = client.read(&mut sink).await;

    // WAIT FOR THE EVENT LINE, which is the file the credential must not be in.
    let events = fixture.dir.join(EVENTS_FILE);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let text = std::fs::read_to_string(&events).unwrap_or_default();
        if text.contains("forward.refused") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "no refusal was recorded, so this test would prove nothing: {text}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // THE SWEEP: every file in the directory, byte for byte.
    let mut hits = Vec::new();
    let mut seen = Vec::new();
    for entry in std::fs::read_dir(&fixture.dir).expect("the fixture directory") {
        let entry = entry.expect("an entry");
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let bytes = std::fs::read(entry.path()).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        seen.push(name.clone());
        if text.contains(password) {
            hits.push(name);
        }
    }
    assert!(
        seen.iter().any(|name| name == FORWARDS_FILE),
        "the table was among the files swept: {seen:?}"
    );
    assert!(
        seen.iter().any(|name| name == EVENTS_FILE),
        "the event log was among the files swept: {seen:?}"
    );
    assert_eq!(
        hits,
        vec![FORWARDS_FILE.to_owned()],
        "the password is in exactly the table, not in {hits:?}"
    );
}
