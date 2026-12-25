use super::{
    validate_gray_buffer, DisplayBackend, DisplayError, DrawGrayRequest, NullDisplay, Waveform,
};

#[test]
fn draw_gray_rejects_a_buffer_shorter_than_its_dimensions() {
    assert_eq!(
        validate_gray_buffer(&[0; 3], 2, 2),
        Err(DisplayError::InvalidBuffer)
    );
    let display = NullDisplay;
    assert_eq!(
        display.draw_gray(DrawGrayRequest::full_screen(
            &[0; 3],
            2,
            2,
            Waveform::Gc16,
            false
        )),
        Err(DisplayError::InvalidBuffer)
    );
    assert_eq!(
        display.draw_gray(DrawGrayRequest::full_screen(
            &[0; 4],
            2,
            2,
            Waveform::Gc16,
            false
        )),
        Ok(())
    );
    assert_eq!(display.wait_for_complete(), Ok(()));
}

#[test]
fn display_error_variants_and_formatting() {
    assert_ne!(DisplayError::InvalidBuffer, DisplayError::InvalidLayout);
    assert_ne!(DisplayError::InvalidBuffer, DisplayError::Os(libc::EBUSY));
    assert_eq!(DisplayError::Os(libc::EBUSY), DisplayError::Os(libc::EBUSY));
    assert_ne!(
        DisplayError::Os(libc::EBUSY),
        DisplayError::Os(libc::EAGAIN)
    );

    assert!(!DisplayError::InvalidBuffer.to_string().is_empty());
    assert!(!DisplayError::InvalidLayout.to_string().is_empty());
    let os_msg = DisplayError::Os(libc::EBUSY).to_string();
    assert!(!os_msg.is_empty());
    assert!(os_msg.contains(&libc::EBUSY.to_string()));
}
