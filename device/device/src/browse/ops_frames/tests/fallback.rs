//! The labelled fallback ladder.

use super::*;

#[test]
fn fallback_ladder_is_labelled_and_exhausts_at_polling() {
    assert_eq!(
        select_fallback(true, true, true),
        FallbackTier::WebCodecsH264
    );
    assert_eq!(
        select_fallback(false, true, true),
        FallbackTier::WsH264AnnexB
    );
    assert_eq!(select_fallback(false, false, true), FallbackTier::WsJpeg);
    assert_eq!(select_fallback(false, false, false), FallbackTier::Poll1500);
    let mut tier = FallbackTier::WebCodecsH264;
    let mut labels = vec![tier.label()];
    while let Some(next) = tier.step_down() {
        tier = next;
        labels.push(tier.label());
    }
    assert_eq!(labels.len(), 4);
    assert_eq!(tier, FallbackTier::Poll1500);
    assert!(!tier.is_live());
    assert!(labels[3].contains("polled, not live"));
    assert_eq!(FallbackTier::from_wire(tier.wire()), Some(tier));
}
