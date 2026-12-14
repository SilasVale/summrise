//! Reading the history back: the bounded tail, the UTF-8 row boundaries and the request limits.

#[cfg(unix)]
use super::history::read_capped;
#[cfg(unix)]
use super::*;

#[cfg(unix)]
/// A command line is bounded before anything is spawned: the history stores it, so an unbounded one
/// is an unbounded row.
#[cfg(unix)]
#[test]
fn a_command_line_over_the_cap_is_refused_before_the_spawn() {
    let limits = Limits::default();
    let long = "x".repeat(limits.max_command_bytes + 1);
    let request = ExecRequest {
        command: long,
        ..ExecRequest::default()
    };
    match validate(&request, &limits) {
        Err(RunsError::CommandTooLarge { len, max }) => {
            assert!(len > max);
            assert_eq!(max, limits.max_command_bytes);
        }
        other => panic!("a huge command must be refused, got {other:?}"),
    }

    // Arguments count too, and the separator between them.
    let argument = "y".repeat(limits.max_command_bytes);
    let request = ExecRequest {
        command: "cmd".to_owned(),
        args: vec![argument],
        ..ExecRequest::default()
    };
    assert!(matches!(
        validate(&request, &limits),
        Err(RunsError::CommandTooLarge { .. })
    ));
}

/// The history read keeps the newest rows when the file is larger than the window.
#[cfg(unix)]
#[test]
fn a_history_read_keeps_the_tail_when_the_file_exceeds_the_window() {
    let dir = TempDir::new("runs-history-window");
    let path = dir.join("runs.jsonl");
    let mut body = String::new();
    for index in 0..50 {
        body.push_str(&format!("{{\"index\":{index}}}\n"));
    }
    fs::write(&path, &body).expect("the history is writable");
    // A window that can hold only the last few rows: the first line is a fragment and is dropped.
    let text = read_capped(&path, 40)
        .expect("the read succeeds")
        .expect("a file");
    assert!(
        !text.starts_with("{\"index\":49"),
        "the fragment is dropped: {text}"
    );
    assert!(
        text.trim_end().ends_with("\"index\":49}"),
        "the tail survives: {text}"
    );
    assert!(
        !text.contains("\"index\":0}"),
        "the head is not read: {text}"
    );
    assert_eq!(
        text.lines().count(),
        3,
        "three whole rows fit in forty bytes"
    );
}

// UTF-8 tail regressions: the discarded first fragment is not a retained row.
#[cfg(unix)]
#[test]
fn history_tail_drops_split_three_byte_characters_before_decoding() {
    let dir = TempDir::new("runs-history-three-byte");
    let path = dir.join("runs.jsonl");
    fs::write(&path, "[\"汉\"]\n{\"id\":1}\n").expect("the history is writable");
    // Seventeen bytes total: offsets 3 and 4 are inside the three-byte character.
    for cap in [14, 13] {
        let text = read_capped(&path, cap)
            .expect("a discarded UTF-8 fragment must not reject valid following rows")
            .expect("a file");
        assert_eq!(text, "{\"id\":1}\n", "cap={cap}");
    }
}

#[cfg(unix)]
#[test]
fn history_tail_drops_split_four_byte_characters_before_decoding() {
    let dir = TempDir::new("runs-history-four-byte");
    let path = dir.join("runs.jsonl");
    fs::write(&path, "[\"😀\"]\n{\"id\":2}\n").expect("the history is writable");
    // Eighteen bytes total: offsets 3, 4 and 5 are inside the four-byte character.
    for cap in [15, 14, 13] {
        let text = read_capped(&path, cap)
            .expect("a discarded UTF-8 fragment must not reject valid following rows")
            .expect("a file");
        assert_eq!(text, "{\"id\":2}\n", "cap={cap}");
    }
}

#[cfg(unix)]
#[test]
fn history_tail_keeps_complete_utf8_rows_at_and_below_the_cap() {
    let dir = TempDir::new("runs-history-whole-utf8");
    let path = dir.join("runs.jsonl");
    let body = "[\"汉\"]\n[\"😀\"]\n";
    fs::write(&path, body).expect("the history is writable");
    for cap in [17, 18] {
        assert_eq!(read_capped(&path, cap).unwrap().unwrap(), body);
    }
    fs::write(&path, "discard\n[\"汉😀\"]\n").expect("the history is writable");
    assert_eq!(read_capped(&path, 13).unwrap().unwrap(), "[\"汉😀\"]\n");
}

#[cfg(unix)]
#[test]
fn history_tail_rejects_invalid_utf8_in_retained_rows() {
    let dir = TempDir::new("runs-history-invalid-utf8");
    let path = dir.join("runs.jsonl");
    fs::write(&path, b"x\n[\xff]\n").expect("the history is writable");
    for cap in [5, 6] {
        match read_capped(&path, cap) {
            Err(RunsError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::InvalidData),
            other => panic!("invalid retained UTF-8 must remain an error: {other:?}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn history_tail_drops_an_unterminated_utf8_fragment() {
    let dir = TempDir::new("runs-history-no-newline-utf8");
    let path = dir.join("runs.jsonl");
    fs::write(&path, "[\"汉\"]").expect("the history is writable");
    assert_eq!(read_capped(&path, 3).unwrap().unwrap(), "");
    assert_eq!(read_capped(&path, 7).unwrap().unwrap(), "[\"汉\"]");
}

#[cfg(unix)]
#[test]
fn history_tail_preserves_empty_ascii_and_unterminated_rows() {
    let dir = TempDir::new("runs-history-ascii-boundaries");
    let path = dir.join("runs.jsonl");
    for (body, cap, expected) in [
        ("", 0, ""),
        ("abc", 3, "abc"),
        ("abc", 2, ""),
        ("abc", 0, ""),
        ("ab\ncd", 4, "cd"),
    ] {
        fs::write(&path, body).expect("the history is writable");
        assert_eq!(read_capped(&path, cap).unwrap().unwrap(), expected);
    }
}
// End UTF-8 tail regressions.
