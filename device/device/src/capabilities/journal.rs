//! `journal`: the declaration's implementation. The bus is `summrise_bus`; this module is the tool
//! surface and the document shapes its answers have.

mod dispatch;
#[cfg(test)]
pub use self::dispatch::names;
pub use self::dispatch::{call, owns};

mod documents;

mod parse;

#[cfg(test)]
mod tests {
    use super::documents::row_failed;
    use serde_json::json;

    /// `journal.day` follows the one `ok` the device publishes. Nothing less than a real boolean
    /// `true` is a success: an absent `ok`, a null, or a string that merely looks like one is a
    /// failed call, never a silent success.
    #[test]
    fn a_row_without_ok_counts_as_failed() {
        assert!(!row_failed(&json!({"ok": true})));
        assert!(row_failed(&json!({"ok": false})));
        assert!(row_failed(&json!({})), "a missing ok is not a success");
        assert!(
            row_failed(&json!({"ok": "true"})),
            "a non-bool ok is not a success"
        );
        assert!(
            row_failed(&json!({"ok": null})),
            "a null ok is not a success"
        );
    }
}
