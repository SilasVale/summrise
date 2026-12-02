//! The panel file-diff wire shape and its pure projection from the bounded diff engine.
//!
//! This module owns no filesystem access, no session keying and no error sentence: it turns an
//! already-bounded [`Diff`] into the JSON document the Files pane reads. Keeping the projection
//! here puts the honesty flags — the engine's own cap flag OR the caller's after-side read flag —
//! in one place that can be tested without a router.

use serde::Serialize;

use crate::files_baseline::{Diff, DiffLineKind};

/// One rendered diff line. `text` is UTF-8; the panel inserts it as text, never as HTML.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct DiffLineView {
    pub kind: DiffLineKindView,
    pub text: String,
}

/// The fixed wire spelling of a rendered line's kind.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DiffLineKindView {
    Context,
    Added,
    Removed,
}

/// Whether a baseline existed for the requested session and boot. A missing baseline is a typed
/// 404 at the endpoint, so a successful view normally says `available`; `none` is the honest wire
/// word for a caller that renders a view without one.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum DiffBaselineState {
    Available,
    None,
}

/// The wire document: bounded lines plus honest state instead of a guessed "no changes".
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileDiffView {
    pub schema_version: u8,
    pub path: String,
    pub session: String,
    pub baseline: DiffBaselineState,
    pub new_file: bool,
    pub truncated: bool,
    pub lines: Vec<DiffLineView>,
}

/// Project a bounded engine result into the wire document.
///
/// `after_truncated` is the after-side read's own flag, which the engine cannot see: its signature
/// takes raw bytes with no companion flag. OR-ing it here is what keeps an over-cap current file
/// with only a few changed lines from being presented as a complete, unqualified diff (review A1).
pub(crate) fn project_diff(
    path: String,
    session: String,
    has_baseline: bool,
    diff: Diff,
    after_truncated: bool,
) -> FileDiffView {
    FileDiffView {
        schema_version: 1,
        path,
        session,
        baseline: if has_baseline {
            DiffBaselineState::Available
        } else {
            DiffBaselineState::None
        },
        new_file: diff.new_file,
        // One honest flag for both caps: if either side was cut, this is not the whole story.
        truncated: diff.truncated || after_truncated,
        lines: diff
            .lines
            .into_iter()
            .map(|line| DiffLineView {
                kind: match line.kind {
                    DiffLineKind::Context => DiffLineKindView::Context,
                    DiffLineKind::Added => DiffLineKindView::Added,
                    DiffLineKind::Removed => DiffLineKindView::Removed,
                },
                text: line.text,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files_baseline::DiffLine;

    fn sample(engine_truncated: bool) -> Diff {
        Diff {
            lines: vec![DiffLine {
                kind: DiffLineKind::Added,
                text: "one added line".to_owned(),
            }],
            truncated: engine_truncated,
            new_file: false,
        }
    }

    #[test]
    fn projection_ors_the_after_side_truncation_flag() {
        let clean = project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            true,
            sample(false),
            false,
        );
        assert!(!clean.truncated);

        let after_cut = project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            true,
            sample(false),
            true,
        );
        assert!(after_cut.truncated, "the after-side cap must be visible");

        let both = project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            true,
            sample(true),
            false,
        );
        assert!(both.truncated, "the engine's cap must be visible");

        let both_caps = project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            true,
            sample(true),
            true,
        );
        assert!(both_caps.truncated);
    }

    #[test]
    fn projection_writes_the_fixed_wire_words() {
        let diff = Diff {
            lines: vec![
                DiffLine {
                    kind: DiffLineKind::Context,
                    text: "same".to_owned(),
                },
                DiffLine {
                    kind: DiffLineKind::Removed,
                    text: "gone".to_owned(),
                },
                DiffLine {
                    kind: DiffLineKind::Added,
                    text: "here".to_owned(),
                },
            ],
            truncated: false,
            new_file: false,
        };
        let value = serde_json::to_value(project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            true,
            diff,
            false,
        ))
        .expect("the view serializes");
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["baseline"], "available");
        assert_eq!(value["lines"][0]["kind"], "context");
        assert_eq!(value["lines"][1]["kind"], "removed");
        assert_eq!(value["lines"][2]["kind"], "added");

        let empty = Diff {
            lines: Vec::new(),
            truncated: false,
            new_file: true,
        };
        let value = serde_json::to_value(project_diff(
            "a.txt".to_owned(),
            "w-a".to_owned(),
            false,
            empty,
            false,
        ))
        .expect("the view serializes");
        assert_eq!(value["baseline"], "none");
        assert_eq!(value["new_file"], true);
        assert_eq!(value["lines"].as_array().expect("a line list").len(), 0);
    }
}
