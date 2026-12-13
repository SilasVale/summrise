use super::*;

#[test]
fn the_ring_keeps_the_newest_cap_bytes_and_refuses_lost_cursors() {
    let mut ring = Ring::new(8);
    ring.append(b"0123456789");

    assert_eq!(ring.total(), 10);
    assert_eq!(ring.earliest(), 2);
    assert!(
        matches!(
            ring.read_from(0, None),
            Err(PtyError::CursorTooOld {
                cursor: 0,
                earliest: 2
            })
        ),
        "bytes the ring dropped are not invented"
    );
    assert!(matches!(
        ring.read_from(11, None),
        Err(PtyError::CursorAhead {
            cursor: 11,
            total: 10
        })
    ));

    assert_eq!(
        ring.read_from(2, None).expect("the retained tail reads"),
        (b"23456789".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(9, None)
            .expect("a mid-tail cursor reads only what follows"),
        (b"9".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(10, None)
            .expect("a caught-up cursor reads nothing"),
        (Vec::new(), 10)
    );

    // A page is the oldest bytes from the cursor, and its cursor advances by exactly what it
    // carried — never to the ring's end.
    assert_eq!(
        ring.read_from(2, Some(3)).expect("a page reads"),
        (b"234".to_vec(), 5)
    );
    assert_eq!(
        ring.read_from(5, Some(100))
            .expect("a page larger than the tail reads the tail"),
        (b"56789".to_vec(), 10)
    );
    assert_eq!(
        ring.read_from(10, Some(1))
            .expect("a caught-up page is empty"),
        (Vec::new(), 10)
    );
    // The limit does not soften a refusal: a dropped cursor and a cursor past the end are the
    // same typed errors they are without one.
    assert!(matches!(
        ring.read_from(0, Some(1)),
        Err(PtyError::CursorTooOld { .. })
    ));
    assert!(matches!(
        ring.read_from(11, Some(1)),
        Err(PtyError::CursorAhead { .. })
    ));
}

#[test]
fn a_screen_drops_the_escapes_a_terminal_would_consume() {
    let raw = b"\x1b[31mred\x1b[0m plain\r\n\x1b]0;title\x07after";
    assert_eq!(screen_text(raw, 10), "red plain\nafter");
}

#[test]
fn a_screen_keeps_only_the_last_lines_a_person_would_see() {
    let raw = b"one\n\ntwo\nthree\n";
    assert_eq!(screen_text(raw, 2), "two\nthree");
    assert_eq!(screen_text(raw, 10), "one\n\ntwo\nthree");
    assert_eq!(screen_text(raw, 0), "");
}

#[test]
fn a_screen_strips_an_osc_terminated_by_st() {
    let raw = b"a\x1b]8;;https://example.test\x1b\\b";
    assert_eq!(screen_text(raw, 10), "ab");
}
