use super::*;

#[test]
fn keyboard_state_machine_tracks_modifiers_and_jis_keys() {
    let mut ksm = KeyboardStateMachine::new();
    // Press Left Shift (42) + A (30)
    assert!(ksm
        .feed(RawEvdevEvent {
            ev_type: EV_KEY,
            code: KEY_LEFTSHIFT,
            value: 1,
        })
        .is_none());
    let s = ksm
        .feed(RawEvdevEvent {
            ev_type: EV_KEY,
            code: 30,
            value: 1,
        })
        .unwrap();
    assert_eq!(s.key, KeyCode::A);
    assert!(s.shift);
    assert!(!s.ctrl);

    // Release Shift, press Henkan (92)
    ksm.feed(RawEvdevEvent {
        ev_type: EV_KEY,
        code: KEY_LEFTSHIFT,
        value: 0,
    });
    let h = ksm
        .feed(RawEvdevEvent {
            ev_type: EV_KEY,
            code: 92,
            value: 1,
        })
        .unwrap();
    assert_eq!(h.key, KeyCode::Henkan);
    assert!(!h.shift);
}
