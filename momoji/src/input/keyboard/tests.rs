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

#[test]
fn function_and_dedicated_keys_decode_with_and_without_shift() {
    let cases = [
        (59, KeyCode::F1),
        (60, KeyCode::F2),
        (61, KeyCode::F3),
        (62, KeyCode::F4),
        (63, KeyCode::F5),
        (87, KeyCode::F11),
        (88, KeyCode::F12),
        (93, KeyCode::KatakanaHiragana),
        (125, KeyCode::LeftMeta),
    ];
    let mut ksm = KeyboardStateMachine::new();
    for (code, expected) in cases {
        assert_eq!(linux_keycode_to_ime(code), Some(expected), "code={code}");
        let plain = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code,
                value: 1,
            })
            .expect("plain key press");
        assert_eq!(plain.key, expected);
        assert!(!plain.shift && !plain.ctrl && !plain.alt);
    }

    ksm.feed(RawEvdevEvent {
        ev_type: EV_KEY,
        code: KEY_LEFTSHIFT,
        value: 1,
    });
    for (code, expected) in cases {
        let shifted = ksm
            .feed(RawEvdevEvent {
                ev_type: EV_KEY,
                code,
                value: 1,
            })
            .expect("shifted key press");
        assert_eq!(shifted.key, expected);
        assert!(shifted.shift && !shifted.ctrl && !shifted.alt);
    }
}
