//! The process tests, split out of `terminal/tests.rs`.

use super::*;

#[test]
fn a_number_is_found_wherever_the_prompt_put_it() {
    // The shape a CI runner produced: the shell echoed the command, then printed its prompt, then
    // ran it. The echo must be skipped (`$$` is not a number) and the prompt must not be required
    // to be absent.
    assert_eq!(
        number_after("$ echo PID=$$\r\n$ PID=3769\r\n$ ", "PID="),
        Some(3769)
    );
    assert_eq!(number_after("$ echo BG=$!\r\nBG=42\r\n$ ", "BG="), Some(42));
    assert_eq!(number_after("PID=3769", "PID="), Some(3769));
    assert_eq!(number_after("no marker here", "PID="), None);
    assert_eq!(number_after("PID=$! still not a number", "PID="), None);
    // A marker followed by a prompt or a word is not a number; only `<marker><digits>` counts.
    assert_eq!(number_after("PID= value 7", "PID="), None);
}

#[test]
fn a_size_of_zero_or_beyond_the_cap_is_refused() {
    for (rows, cols) in [
        (0, 80),
        (24, 0),
        (MAX_DIMENSION + 1, 80),
        (24, MAX_DIMENSION + 1),
    ] {
        let error = validate_size(rows, cols).expect_err("that size is outside the cap");
        assert!(
            matches!(error, PtyError::InvalidSize { .. }),
            "{rows}x{cols}: {error:?}"
        );
    }
    validate_size(1, 1).expect("the smallest terminal is legal");
    validate_size(MAX_DIMENSION, MAX_DIMENSION).expect("the largest terminal is legal");
}
