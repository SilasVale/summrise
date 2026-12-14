//! What applying one snapshot did to the pin: the closed set the caller reports.

/// What applying one snapshot did to the pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    /// A strictly higher epoch replaced the pin and was persisted.
    Replaced,
    /// The same epoch and the same set: nothing changed.
    Unchanged,
    /// The same epoch with a different set: ignored, never merged.
    EqualEpochIgnored,
    /// The epoch is below the pin: it can never lower it.
    Stale,
    /// `SUMMRISE_C2_REVOCATIONS=0`: the frame is ignored and the file is kept.
    Disabled,
}
