use std::ffi::CString;

extern "C" {
    fn kdp_fb_init(out_w: *mut i32, out_h: *mut i32) -> i32;
    fn kdp_fb_close();
    fn kdp_fb_draw_gray(
        data: *const u8,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        wfm_code: i32,
        is_flashing: i32,
    ) -> i32;
    fn kdp_fb_clear(gray: u8) -> i32;
    fn kdp_fb_print_status(msg: *const std::os::raw::c_char) -> i32;
    fn kdp_fb_save_screen() -> i32;
    fn kdp_fb_restore_screen() -> i32;
    fn kdp_fb_full_refresh() -> i32;
    fn kdp_fb_soft_refresh() -> i32;
}

pub struct FbInk {
    pub width: u16,
    pub height: u16,
}

impl FbInk {
    pub fn open() -> Result<Self, i32> {
        let mut w: i32 = 0;
        let mut h: i32 = 0;
        let rc = unsafe { kdp_fb_init(&mut w, &mut h) };
        if rc != 0 {
            return Err(rc);
        }
        Ok(Self {
            width: w.max(0) as u16,
            height: h.max(0) as u16,
        })
    }

    pub fn draw_gray(
        &self,
        data: &[u8],
        w: u16,
        h: u16,
        x: u16,
        y: u16,
        wfm_code: i32,
        is_flashing: bool,
    ) -> Result<(), i32> {
        let required_len = usize::from(w).checked_mul(usize::from(h)).ok_or(-1)?;
        if data.len() < required_len {
            return Err(-1);
        }

        let rc = unsafe {
            kdp_fb_draw_gray(
                data.as_ptr(),
                w as i32,
                h as i32,
                x as i32,
                y as i32,
                wfm_code,
                if is_flashing { 1 } else { 0 },
            )
        };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }

    pub fn clear(&self, gray: u8) -> Result<(), i32> {
        let rc = unsafe { kdp_fb_clear(gray) };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }

    pub fn print_status(&self, msg: &str) {
        if let Ok(c_str) = CString::new(msg) {
            unsafe {
                let _ = kdp_fb_print_status(c_str.as_ptr());
            }
        }
    }

    pub fn save_screen(&self) -> Result<(), i32> {
        let rc = unsafe { kdp_fb_save_screen() };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }

    pub fn restore_screen(&self) -> Result<(), i32> {
        let rc = unsafe { kdp_fb_restore_screen() };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }

    pub fn full_refresh(&self) -> Result<(), i32> {
        let rc = unsafe { kdp_fb_full_refresh() };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }

    pub fn soft_refresh(&self) -> Result<(), i32> {
        let rc = unsafe { kdp_fb_soft_refresh() };
        if rc < 0 {
            Err(rc)
        } else {
            Ok(())
        }
    }
}

impl Drop for FbInk {
    fn drop(&mut self) {
        unsafe {
            kdp_fb_close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FbInk;

    #[test]
    fn draw_gray_rejects_a_buffer_shorter_than_its_dimensions() {
        let fb = FbInk {
            width: 2,
            height: 2,
        };

        assert_eq!(fb.draw_gray(&[0; 3], 2, 2, 0, 0, 2, false), Err(-1));
    }
}
