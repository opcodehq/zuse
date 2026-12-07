//! Deterministic barriers exercise the production capture/phrase coordinator.
use super::*;

#[test]
fn delivery_keeps_spoken_order_when_responses_race() {
    let mut delivery = Delivery::default();
    let (first, second, third) = (delivery.reserve(), delivery.reserve(), delivery.reserve());
    assert_eq!(delivery.arrive(third, "third".into()), None);
    assert_eq!(delivery.arrive(second, " ".into()), None);
    assert!(delivery.pending());
    assert_eq!(
        delivery.arrive(first, " first ".into()),
        Some("first third")
    );
    assert!(!delivery.pending());
}
